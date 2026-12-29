#![windows_subsystem = "windows"]

mod dates;
mod glass;
mod history;
mod model;
mod notion;
mod quick;
mod rules;
mod schema;
mod store;
mod sync;
mod win;

use chrono::{Datelike, Duration, Local, NaiveDate, NaiveDateTime};
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use model::{
    Board, Priority, Recurrence, Reminder, Status, Step, StepKind, Task,
};
use history::History;
use rules::{Contact, Notice};
use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use store::Store;

slint::include_modules!();

const MAX_DEADLINES: usize = 3;
/// Nom du fichier du deuxième tableau.
const SECOND: &str = "tableau-2";

/// Colonnes affichées dans une fenêtre : rang dans le tableau, nom, cartes.
type Shown = Vec<(usize, String, Vec<Row>)>;

struct App {
    /// Tableau affiché. Porte toujours les réglages à jour.
    board: RefCell<Board>,
    /// L'autre tableau, et l'historique d'annulation qui va avec.
    parked: RefCell<(Board, History)>,
    /// 0 pour le tableau principal, 1 pour le deuxième.
    active: Cell<usize>,
    /// Tableau de la tâche ouverte dans l'éditeur.
    editor_board: Cell<usize>,
    stores: [Store; 2],
    /// Faux avec `TABLEAU_DATA` : une instance de test ne touche pas au registre.
    real: bool,
    main: MainWindow,
    widget: WidgetWindow,
    quick: QuickWindow,
    tray: Tray,
    /// Éditeur tel qu'ouvert, pour savoir s'il reste des modifications.
    opened: RefCell<(EditorVm, Vec<StepVm>)>,
    shown_main: RefCell<Shown>,
    shown_widget: RefCell<Shown>,
    /// Place de la fenêtre principale avant d'être masquée.
    main_position: Cell<Option<slint::PhysicalPosition>>,
    look_timer: Timer,
    history: RefCell<History>,
    /// Cartes dont toutes les étapes sont montrées : (dans le widget ?, tâche).
    expanded: RefCell<HashSet<(bool, u64)>>,
    /// Décalage de la vue semaine, en groupes de 7 jours.
    week: Cell<i64>,
    today: Cell<NaiveDate>,
    timers: RefCell<Vec<Timer>>,
    notion: [std::sync::mpsc::Sender<notion::Cmd>; 2],
}

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

/// Exécute `f` sur le fil de l'interface, depuis n'importe quel fil.
fn on_ui(f: impl FnOnce(&Rc<App>) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || {
        let app = APP.with(|a| a.borrow().clone());
        if let Some(app) = app {
            f(&app);
        }
    });
}

/// Appelé par Windows, sur le fil de l'interface, quand la fenêtre active change.
fn foreground_changed() {
    on_ui(|a| a.leave_quick());
}

fn now() -> NaiveDateTime {
    Local::now().naive_local()
}

fn today() -> NaiveDate {
    now().date()
}

/// Contenu comparable d'une carte, pour ne redessiner que ce qui change.
#[derive(Clone, PartialEq)]
struct Row {
    card: CardVm,
    deadlines: Vec<DeadlineVm>,
}

fn row(t: &Task, column: usize, today: NaiveDate, reply_days: i64, expanded: bool) -> Row {
    let mut deadlines: Vec<DeadlineVm> = rules::deadlines(t, today, reply_days)
        .into_iter()
        .map(|d| DeadlineVm {
            text: d.text.into(),
            level: d.level as i32,
            step: d.step.map_or(-1, |i| i as i32),
            done: false,
            contact: d.contact as i32,
        })
        .collect();
    let plain = |i: usize| DeadlineVm {
        text: if t.steps[i].text.is_empty() { "Étape".into() } else { t.steps[i].text.as_str().into() },
        level: rules::Level::Low as i32,
        step: i as i32,
        done: t.steps[i].done,
        contact: 0,
    };
    let undated = rules::undated_steps(t);
    let expanded = expanded && !t.steps.is_empty();
    let mut more = 0;
    if expanded {
        deadlines.extend(undated.into_iter().map(plain));
        deadlines.extend((0..t.steps.len()).filter(|&i| t.steps[i].done).map(plain));
    } else {
        more = deadlines.len().saturating_sub(MAX_DEADLINES) + undated.len();
        deadlines.truncate(MAX_DEADLINES);
    }
    let steps = if t.steps.is_empty() {
        String::new()
    } else {
        format!("{}/{}", t.steps.iter().filter(|s| s.done).count(), t.steps.len())
    };
    Row {
        card: CardVm {
            id: t.id as i32,
            title: t.title.as_str().into(),
            project: std::iter::once(&t.project)
                .chain(&t.labels)
                .filter(|p| !p.is_empty())
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(" · ")
                .into(),
            priority: t.priority as i32,
            column: column as i32,
            done: t.status == Status::Done,
            deadlines: ModelRc::default(),
            more: more as i32,
            expanded,
            steps: steps.into(),
            recurring: t.recurrence != Recurrence::None,
            notes: !t.notes.trim().is_empty(),
            done_text: t
                .completed_at
                .map(|d| format!("Terminée {}", dates::short(d.date(), today)))
                .unwrap_or_default()
                .into(),
        },
        deadlines,
    }
}

fn find_links(text: &str) -> Vec<SharedString> {
    let mut out: Vec<SharedString> = text
        .split_whitespace()
        .filter_map(|w| {
            let start = w.find("https://").or_else(|| w.find("http://"))?;
            Some(w[start..].trim_end_matches([')', ']', '>', ',', '.', ';', '"', '»']).into())
        })
        .collect();
    out.dedup();
    out
}

fn look_vm(l: &model::Look) -> LookVm {
    LookVm {
        style: l.style,
        tint: l.tint,
        glass_opacity: l.glass_opacity as f32,
        card_opacity: l.card_opacity as f32,
        radius: l.radius as f32,
        text_size: l.text_size,
        header: l.header,
        todo: l.columns[0],
        doing: l.columns[1],
        blocked: l.columns[2],
        done: l.columns[3],
    }
}

fn model<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(v))
}

impl App {
    fn persist(&self) {
        // Les réglages vivent dans le fichier du tableau principal, même quand l'autre est affiché.
        self.parked.borrow_mut().0.settings = self.board.borrow().settings.clone();
        let (board, parked) = (self.board.borrow(), self.parked.borrow());
        let boards = if self.active.get() == 0 { [&*board, &parked.0] } else { [&parked.0, &*board] };
        for (store, board) in self.stores.iter().zip(boards) {
            if store.name != SECOND || board.linked.is_some() {
                if let Err(e) = store.save(board, today()) {
                    self.main.set_notice(format!("Enregistrement impossible : {e}").into());
                }
            }
        }
    }

    // --- Deux tableaux, un seul affiché ---

    fn swap(&self) {
        let settings = self.board.borrow().settings.clone();
        {
            let mut parked = self.parked.borrow_mut();
            std::mem::swap(&mut *self.board.borrow_mut(), &mut parked.0);
            std::mem::swap(&mut *self.history.borrow_mut(), &mut parked.1);
        }
        self.board.borrow_mut().settings = settings;
        self.active.set(1 - self.active.get());
    }

    /// Exécute `f` sur un tableau, affiché ou non, sans changer ce que voit l'utilisateur.
    fn on_board<R>(&self, slot: usize, f: impl FnOnce() -> R) -> R {
        let other = slot != self.active.get();
        if other {
            self.swap();
        }
        let out = f();
        if other {
            self.swap();
            self.refresh();
        }
        out
    }

    fn show_board(&self, slot: usize) {
        if slot == self.active.get() || slot == 1 && self.parked.borrow().0.linked.is_none() {
            return;
        }
        if self.main.get_editing() {
            if self.editor_dirty() {
                self.show_main();
                self.main.set_confirm_discard(true);
                return;
            }
            self.main.set_editing(false);
        }
        self.swap();
        self.expanded.borrow_mut().clear();
        self.main.set_search("".into());
        self.main.set_archive_search("".into());
        self.main.set_filter_project(0);
        self.main.set_filter_priority(0);
        self.main.set_snack("".into());
        self.board.borrow_mut().settings.show_second = slot == 1;
        self.persist();
        self.refresh();
    }

    /// Retire le deuxième tableau de l'application, sans rien changer dans Notion.
    fn remove_second(&self) {
        if self.active.get() == 1 {
            if self.main.get_editing() {
                self.main.set_editing(false);
            }
            self.show_board(0);
        }
        *self.parked.borrow_mut() = Default::default();
        self.stores[1].remove();
        self.persist();
        self.refresh();
    }

    fn refresh_boards(&self) {
        let (board, parked) = (self.board.borrow(), self.parked.borrow());
        let second = board.linked.as_ref().or(parked.0.linked.as_ref());
        let names: Vec<SharedString> = std::iter::once("Mes tâches".into())
            .chain(second.map(|l| if l.name.is_empty() { "Tableau 2".into() } else { l.name.as_str().into() }))
            .collect();
        self.tray.set_other_board(names.get(1 - self.active.get()).cloned().unwrap_or_default());
        let columns = board.columns();
        let column_names: Vec<SharedString> = columns.iter().map(|c| c.name.as_str().into()).collect();
        let linked = board.linked.as_ref();
        for logic in [self.main.global::<Logic>(), self.widget.global::<Logic>()] {
            if logic.get_boards().iter().ne(names.iter().cloned()) {
                logic.set_boards(model(names.clone()));
            }
            if logic.get_column_names().iter().ne(column_names.iter().cloned()) {
                logic.set_column_names(model(column_names.clone()));
            }
            logic.set_board(self.active.get() as i32);
            logic.set_linked(linked.is_some());
            logic.set_has_project(linked.is_none_or(|l| l.has("Projet")));
        }
    }

    /// Colonnes montrées par le widget : celles dont le type est coché dans les réglages.
    fn widget_columns(&self) -> Vec<bool> {
        let board = self.board.borrow();
        let on = |c: &model::Column| board.settings.look.columns[c.status as usize];
        let columns = board.columns();
        let any = columns.iter().any(on);
        let mut left = glass::COLUMNS;
        columns
            .iter()
            .map(|c| {
                let shown = (!any || on(c)) && left > 0;
                left -= shown as usize;
                shown
            })
            .collect()
    }

    /// Modifie les tâches en gardant de quoi annuler. L'appelant enregistre avec `commit`.
    fn change(&self, label: impl FnOnce(&Board) -> String, snack: bool, f: impl FnOnce(&mut Board)) {
        let (label, before) = {
            let board = self.board.borrow();
            (label(&board), board.tasks.clone())
        };
        f(&mut self.board.borrow_mut());
        self.board.borrow_mut().assign_step_ids();
        if self.board.borrow().tasks == before {
            return;
        }
        self.main.set_snack(if snack { label.as_str().into() } else { "".into() });
        self.history.borrow_mut().record(label, before);
        self.reload_editor();
    }

    /// Une action faite ailleurs (widget, notification) se voit dans un éditeur ouvert mais intact.
    fn reload_editor(&self) {
        let id = self.main.get_editor().id;
        if self.main.get_editing()
            && self.editor_board.get() == self.active.get()
            && id != 0
            && !self.editor_dirty()
            && self.board.borrow().task(id as u64).is_some()
        {
            self.fill_editor(id, 0, "");
        }
    }

    fn undo(&self, redo: bool) {
        // L'éditeur ouvert porte peut-être sur une tâche que l'annulation ferait disparaître.
        if self.main.get_editing() {
            return;
        }
        let done = {
            let (mut history, mut board) = (self.history.borrow_mut(), self.board.borrow_mut());
            let done = if redo { history.redo(&mut board, now()) } else { history.undo(&mut board, now()) };
            board.archive_old(today());
            done
        };
        if done.is_some() {
            self.main.set_snack("".into());
            on_ui(|a| a.commit());
        }
    }

    fn toggle_step(&self, id: u64, step: usize) {
        let label = |b: &Board| match b.task(id).and_then(|t| t.steps.get(step)) {
            Some(s) if s.done => format!("Étape à refaire : « {} »", s.text),
            Some(s) => format!("Étape faite : « {} »", s.text),
            None => String::new(),
        };
        self.change(label, true, |b| b.toggle_step(id, step));
    }

    fn contact_step(&self, id: u64, step: usize) {
        let label = |b: &Board| match b.task(id).and_then(|t| t.steps.get(step)) {
            Some(s) => format!("Contacté aujourd'hui : « {} »", s.text),
            None => String::new(),
        };
        self.change(label, true, |b| b.contact_step(id, step, today()));
    }

    fn set_status(&self, id: u64, status: Status) {
        let name = ["À faire", "En cours", "Bloqué", "Terminé"][status as usize];
        self.change(|b| format!("« {} » vers {name}", title_of(b, id)), true, |b| b.set_status(id, status, now()));
    }

    fn move_to(&self, id: u64, column: usize) {
        let name = self.board.borrow().columns().get(column).map(|c| c.name.clone()).unwrap_or_default();
        self.change(|b| format!("« {} » vers {name}", title_of(b, id)), true, |b| b.move_to(id, column, now()));
    }

    fn check(&self, id: u64) {
        let done = self.board.borrow().task(id).is_some_and(|t| t.status == Status::Done);
        self.set_status(id, if done { Status::Todo } else { Status::Done });
    }

    /// Un tableau lié n'a pas de récurrence, et pas toujours de projet : le mot reste alors dans le titre.
    fn parse_quick(&self, text: &str) -> Task {
        let board = self.board.borrow();
        let mut t = quick::parse(text, now(), &if board.linked.is_some() { vec![] } else { board.projects() });
        if let Some(l) = &board.linked {
            t.recurrence = Recurrence::None;
            if !l.has("Projet") && !t.project.is_empty() {
                t.title = format!("{} #{}", t.title, std::mem::take(&mut t.project));
            }
        }
        t
    }

    fn add_quick(&self, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        let task = self.parse_quick(text);
        self.change(|_| format!("Ajout de « {} »", task.title), false, |b| {
            b.save(task.clone(), now());
        });
        self.commit();
    }

    // --- Saisie éclair ---

    fn show_quick(&self) {
        let w = &self.quick;
        w.set_text("".into());
        let _ = w.show();
        self.with_hwnd(w.as_weak(), |w, h| {
            win::hide_from_taskbar(h);
            let (area, size) = (win::active_work_area(), w.window().size());
            let x = area.left + (area.right - area.left - size.width as i32) / 2;
            let y = area.top + (area.bottom - area.top) / 4;
            w.window().set_position(slint::PhysicalPosition::new(x, y));
            win::bring_to_front(h);
            w.invoke_focus_input();
        });
    }

    fn toggle_quick(&self) {
        if self.quick.window().is_visible() {
            let _ = self.quick.hide();
        } else {
            self.show_quick();
        }
    }

    /// Comme un menu, la barre se ferme quand on va ailleurs. Une saisie commencée est gardée.
    fn leave_quick(&self) {
        let w = self.quick.window();
        if w.is_visible()
            && self.quick.get_text().is_empty()
            && win::hwnd(w).is_some_and(|h| !win::is_foreground(h))
        {
            let _ = self.quick.hide();
        }
    }

    // --- Semaine ---

    fn refresh_week(&self) {
        let (today, board) = (today(), self.board.borrow());
        let first = today + Duration::days(7 * self.week.get());
        let last = first + Duration::days(6);
        let reply = board.settings.reply_days;
        let mut late = Vec::new();
        let mut days: Vec<Vec<(rules::Deadline, &Task)>> = vec![vec![]; 7];
        for t in board.tasks.iter().filter(|t| !t.archived) {
            for d in rules::deadlines(t, today, reply) {
                let Some(date) = d.date else { continue };
                if date < today {
                    late.push((d, t));
                } else if (first..=last).contains(&date) {
                    days[(date - first).num_days() as usize].push((d, t));
                }
            }
        }
        let column = |title: String, value: String, is_today: bool, mut list: Vec<(rules::Deadline, &Task)>| {
            // L'heure d'abord, puis la criticité.
            list.sort_by_key(|(d, t)| {
                let time = t.due_time.filter(|_| d.step.is_none());
                (time.is_none(), time, std::cmp::Reverse(d.level), t.priority, t.id)
            });
            let entries = list.iter().map(|(d, t)| agenda_entry(d, t, today)).collect();
            DayColVm { title: title.into(), value: value.into(), today: is_today, entries: model(entries) }
        };
        let mut out = Vec::new();
        if self.week.get() == 0 && !late.is_empty() {
            out.push(column("En retard".into(), String::new(), false, late));
        }
        for (i, list) in days.into_iter().enumerate() {
            let d = first + Duration::days(i as i64);
            out.push(column(dates::short(d, today), dates::input(d), d == today, list));
        }
        self.main.set_week_days(model(out));
        self.main.set_week_range(format!("{} au {}", dates::short(first, today), dates::short(last, today)).into());
    }

    /// Enregistre puis met à jour l'affichage.
    fn commit(&self) {
        self.persist();
        self.refresh();
        self.send_notion(self.active.get(), notion::Cmd::Changed);
    }

    // --- Notion ---

    fn send_notion(&self, slot: usize, cmd: notion::Cmd) {
        let _ = self.notion[slot].send(cmd);
    }

    fn show_notion(&self, slot: usize, connected: bool, status: &str) {
        if slot == 0 {
            self.main.set_notion_connected(connected);
            self.main.set_notion_status(status.into());
        } else {
            self.main.set_second_connected(connected);
            self.main.set_second_status(status.into());
        }
    }

    /// Fusionne ce que Notion a renvoyé. `None` si l'éditeur contient une saisie non enregistrée :
    /// l'enregistrer après coup écraserait les changements venus de Notion.
    fn merge_notion(
        &self,
        linked: Option<model::Linked>,
        state: &mut sync::State,
        remote: &sync::Remote,
        log: &mut Vec<String>,
    ) -> Option<Vec<sync::Op>> {
        if self.main.get_editing() && self.editor_dirty() {
            return None;
        }
        let slot = linked.is_some() as usize;
        let shown = slot == self.active.get();
        if !shown {
            self.swap();
        }
        let before = self.board.borrow().clone();
        if let Some(l) = linked {
            // Liens d'une autre base, ou fichier local perdu : tout est relu depuis Notion.
            if before.linked.as_ref().is_none_or(|b| b.source != l.source) {
                state.tasks.clear();
            }
            self.board.borrow_mut().link(l);
        }
        let ops = sync::merge(&mut self.board.borrow_mut(), state, remote, now(), log);
        let changed = *self.board.borrow() != before;
        if self.board.borrow().tasks != before.tasks {
            self.history.borrow_mut().clear();
            if shown {
                self.main.set_snack("".into());
            }
        }
        if !shown {
            self.swap();
        }
        if changed {
            self.persist();
            self.refresh();
            let id = self.main.get_editor().id;
            if shown && self.main.get_editing() && id != 0 && self.board.borrow().task(id as u64).is_none() {
                self.main.set_editing(false);
            }
            if shown {
                self.reload_editor();
            }
        }
        Some(ops)
    }

    fn refresh(&self) {
        let today = today();
        self.today.set(today);
        self.refresh_boards();
        let projects = self.board.borrow().projects();
        let all = if self.active.get() == 0 { "Tous les projets" } else { "Toutes les étiquettes" };

        // Le filtre suit le projet choisi même si la liste change.
        let labels: Vec<SharedString> =
            std::iter::once(all.into()).chain(projects.iter().map(|p| p.into())).collect();
        let old = self.main.get_filter_projects();
        let picked = old.row_data(self.main.get_filter_project().max(0) as usize);
        if old.iter().ne(labels.iter().cloned()) {
            let index = picked.and_then(|p| labels.iter().position(|l| *l == p)).unwrap_or(0);
            self.main.set_filter_projects(model(labels));
            self.main.set_filter_project(index as i32);
            self.main.set_projects(model(projects.iter().map(|p| p.into()).collect()));
        }

        let board = self.board.borrow();
        let reply = board.settings.reply_days;
        let mut open: Vec<&Task> = board.tasks.iter().filter(|t| !t.archived).collect();
        open.sort_by_cached_key(|t| rules::sort_key(t, today, reply));

        let query = dates::fold(&self.main.get_search());
        let project = self.main.get_filter_project();
        let project = (project > 0).then(|| projects.get(project as usize - 1)).flatten();
        let priority = self.main.get_filter_priority();
        let matches = |t: &Task| {
            project.is_none_or(|p| *p == t.project || t.labels.contains(p))
                && (priority <= 0 || t.priority as i32 == priority - 1)
                && (query.is_empty()
                    || dates::fold(&format!("{} {} {} {}", t.title, t.project, t.notes, t.labels.join(" ")))
                        .contains(&query))
        };
        let visible = self.widget_columns();
        let columns = |widget: bool, keep: &dyn Fn(&Task) -> bool| -> Shown {
            let expanded = self.expanded.borrow();
            let cells = board.columns().into_iter().enumerate().filter(|(i, _)| !widget || visible[*i]).map(|(i, c)| {
                let mut col: Vec<&&Task> = open.iter().filter(|t| board.column_of(t) == i && keep(t)).collect();
                if c.status == Status::Done {
                    col.sort_by_key(|t| std::cmp::Reverse(t.completed_at));
                }
                let rows =
                    col.into_iter().map(|t| row(t, i, today, reply, expanded.contains(&(widget, t.id)))).collect();
                (i, c.name, rows)
            });
            cells.collect()
        };
        push(&self.shown_main, columns(false, &matches), &self.main.global::<Logic>());
        push(&self.shown_widget, columns(true, &|_| true), &self.widget.global::<Logic>());

        let (mut late, mut due_today) = (0, 0);
        for t in open.iter().filter(|t| t.status != Status::Done) {
            let dates = t.due.into_iter().chain(t.steps.iter().filter(|s| !s.done).filter_map(|s| {
                rules::follow_up(s, reply).or(s.due)
            }));
            match dates.min() {
                Some(d) if d < today => late += 1,
                Some(d) if d == today => due_today += 1,
                _ => {}
            }
        }
        let doing = open.iter().filter(|t| t.status == Status::Doing).count();
        let summary: SharedString =
            format!("{doing} en cours · {due_today} pour aujourd'hui · {late} en retard").into();
        self.main.global::<Logic>().set_summary(summary.clone());
        self.widget.global::<Logic>().set_summary(summary.clone());
        self.tray.set_summary(format!("Tableau\n{summary}").into());
        drop(board);
        let undo: SharedString = self.history.borrow().next_undo().unwrap_or_default().into();
        self.main.global::<Logic>().set_undo_label(undo.clone());
        self.widget.global::<Logic>().set_undo_label(undo);
        self.refresh_week();
        self.refresh_archives();
        // Le verre du widget suit le nombre de colonnes.
        self.apply_look();
    }

    fn refresh_archives(&self) {
        let board = self.board.borrow();
        let query = dates::fold(&self.main.get_archive_search());
        let mut v: Vec<&Task> = board
            .tasks
            .iter()
            .filter(|t| t.archived)
            .filter(|t| dates::fold(&format!("{} {} {}", t.title, t.project, t.notes)).contains(&query))
            .collect();
        v.sort_by_key(|t| std::cmp::Reverse(t.completed_at));
        let rows: Vec<ArchiveVm> = v
            .into_iter()
            .map(|t| ArchiveVm {
                id: t.id as i32,
                title: t.title.as_str().into(),
                project: t.project.as_str().into(),
                date: t.completed_at.map(|d| dates::short(d.date(), today())).unwrap_or_default().into(),
            })
            .collect();
        if self.main.get_archives().iter().ne(rows.iter().cloned()) {
            self.main.set_archives(model(rows));
        }
    }

    fn show_main(&self) {
        let restore = self.main_position.take();
        let _ = self.main.show();
        self.with_hwnd(self.main.as_weak(), move |m, h| {
            if let Some(p) = restore {
                let s = m.window().size();
                if win::on_screen([p.x, p.y, s.width as i32, s.height as i32]) {
                    m.window().set_position(p);
                }
            }
            win::dark_title_bar(h, m.global::<Theme>().get_dark());
            win::bring_to_front(h);
        });
    }

    /// La fenêtre native n'existe parfois qu'un instant après `show` : on réessaie brièvement.
    fn with_hwnd<C: ComponentHandle + 'static>(
        &self,
        weak: slint::Weak<C>,
        f: impl Fn(&C, windows_sys::Win32::Foundation::HWND) + 'static,
    ) {
        fn attempt<C: ComponentHandle + 'static>(
            weak: slint::Weak<C>,
            f: Rc<dyn Fn(&C, windows_sys::Win32::Foundation::HWND)>,
            left: u32,
        ) {
            let Some(c) = weak.upgrade() else { return };
            if let Some(h) = win::hwnd(c.window()) {
                f(&c, h);
            } else if left > 0 {
                let next = c.as_weak();
                Timer::single_shot(std::time::Duration::from_millis(30), move || attempt(next, f, left - 1));
            }
        }
        attempt(weak, Rc::new(f), 100);
    }

    fn toggle_main(&self) {
        let front = self.main.window().is_visible() && win::hwnd(self.main.window()).is_some_and(win::is_foreground);
        if front {
            self.main_position.set(Some(self.main.window().position()));
            let _ = self.main.hide();
        } else {
            self.show_main();
        }
    }

    fn apply_widget(&self) {
        let s = self.board.borrow().settings.clone();
        self.apply_look();
        self.widget.set_locked(s.widget_locked);
        self.tray.set_widget_visible(s.widget_visible);
        if !s.widget_visible {
            self.remember_widget_rect();
            let _ = self.widget.hide();
            return;
        }
        if self.widget.window().is_visible() {
            return;
        }
        let _ = self.widget.show();
        self.with_hwnd(self.widget.as_weak(), move |w, h| {
            let win = w.window();
            match s.widget_rect.filter(|r| win::on_screen(*r) && r[2] >= 170 && r[3] >= 100) {
                Some([x, y, width, height]) => {
                    win.set_position(slint::PhysicalPosition::new(x, y));
                    win.set_size(slint::PhysicalSize::new(width as u32, height as u32));
                }
                None => {
                    let (area, size) = (win::work_area(), win.size());
                    let x = area.right - size.width as i32 - 24;
                    let y = area.bottom - size.height as i32 - 24;
                    win.set_position(slint::PhysicalPosition::new(x, y));
                }
            }
            win::make_widget(h);
        });
    }

    /// Mémorise la place du widget. Renvoie vrai si elle a changé.
    fn remember_widget_rect(&self) -> bool {
        let w = self.widget.window();
        // Réduit par un autre programme, il aurait une taille minuscule.
        if !w.is_visible() || win::hwnd(w).is_none_or(win::is_minimized) {
            return false;
        }
        let (p, s) = (w.position(), w.size());
        let rect = [p.x, p.y, s.width as i32, s.height as i32];
        let mut board = self.board.borrow_mut();
        let changed = s.width > 0 && win::on_screen(rect) && board.settings.widget_rect != Some(rect);
        if changed {
            board.settings.widget_rect = Some(rect);
        }
        changed
    }

    fn load_settings(&self) {
        let s = &self.board.borrow().settings;
        self.main.set_autostart(s.autostart);
        self.main.set_theme_mode(s.theme);
        self.main.set_widget_visible(s.widget_visible);
        self.main.set_widget_locked(s.widget_locked);
        self.main.set_archive_days(s.archive_days as i32);
        self.main.set_reply_days(s.reply_days as i32);
        self.main.global::<Look>().set_v(look_vm(&s.look));
        self.apply_theme(s.theme);
    }

    fn apply_theme(&self, mode: i32) {
        self.main.global::<Theme>().invoke_set_mode(mode);
        self.widget.global::<Theme>().invoke_set_mode(mode);
        self.quick.global::<Theme>().invoke_set_mode(mode);
        self.apply_title_bar();
    }

    /// Accorde la barre de titre, dessinée par Windows, au thème de l'application.
    fn apply_title_bar(&self) {
        if let Some(h) = win::hwnd(self.main.window()) {
            win::dark_title_bar(h, self.main.global::<Theme>().get_dark());
        }
    }

    fn look_changed(&self) {
        let v = self.main.global::<Look>().get_v();
        let mut columns = [v.todo, v.doing, v.blocked, v.done];
        if columns == [false; 4] {
            // Un widget sans aucune colonne serait introuvable sur le bureau.
            columns = self.board.borrow().settings.look.columns;
            let [todo, doing, blocked, done] = columns;
            self.main.global::<Look>().set_v(LookVm { todo, doing, blocked, done, ..v.clone() });
        }
        let look = model::Look {
            style: v.style,
            tint: v.tint,
            glass_opacity: v.glass_opacity.round() as i32,
            card_opacity: v.card_opacity.round() as i32,
            radius: v.radius.round() as i32,
            text_size: v.text_size,
            header: v.header,
            columns,
        };
        let columns_changed = self.board.borrow().settings.look.columns != look.columns;
        self.board.borrow_mut().settings.look = look;
        if columns_changed { self.refresh() } else { self.apply_look() }
        // Un curseur envoie beaucoup de valeurs : une seule écriture, une fois immobile.
        self.look_timer.start(TimerMode::SingleShot, std::time::Duration::from_millis(500), || {
            on_ui(|a| a.persist())
        });
    }

    fn apply_look(&self) {
        let look = self.board.borrow().settings.look.clone();
        let dark = self.widget.global::<Theme>().get_dark();
        let visible = self.widget_columns().iter().filter(|v| **v).count();
        self.widget.global::<Look>().set_v(look_vm(&look));
        glass::configure(glass::Options {
            enabled: look.style == 0,
            dark,
            tint: look.tint.max(0) as usize,
            opacity: look.glass_opacity,
            radius: look.radius as f32,
            header: look.header,
            columns: visible,
        });
        self.widget.global::<Look>().set_columns(visible as i32);
        let tints = glass::TINTS.iter().enumerate().map(|(i, &(r, g, b))| match i {
            0 if !dark => slint::Color::from_rgb_u8(255, 255, 255),
            _ => slint::Color::from_rgb_u8(r, g, b),
        });
        self.main.global::<Look>().set_tints(model(tints.collect()));
        win::refresh_glass();
    }

    fn settings_changed(&self) {
        let autostart = self.main.get_autostart();
        let autostart_changed = {
            let s = &mut self.board.borrow_mut().settings;
            s.theme = self.main.get_theme_mode().clamp(0, 2);
            s.widget_visible = self.main.get_widget_visible();
            s.widget_locked = self.main.get_widget_locked();
            s.archive_days = self.main.get_archive_days() as i64;
            s.reply_days = self.main.get_reply_days() as i64;
            std::mem::replace(&mut s.autostart, autostart) != autostart
        };
        if autostart_changed && self.real && !win::set_autostart(autostart) {
            self.main.set_notice("Impossible de modifier le démarrage automatique.".into());
        }
        self.apply_theme(self.main.get_theme_mode());
        self.apply_widget();
        self.commit();
    }

    // --- Éditeur ---

    fn open_editor(&self, id: i32, status: i32, due: &str) {
        self.show_main();
        // Un éditeur déjà modifié reste ouvert plutôt que d'être écrasé.
        if self.main.get_editing() && self.editor_dirty() {
            self.main.set_confirm_discard(true);
            return;
        }
        self.fill_editor(id, status, due);
        self.main.set_editing(true);
    }

    fn fill_editor(&self, id: i32, status: i32, due: &str) {
        self.editor_board.set(self.active.get());
        let board = self.board.borrow();
        let (vm, steps) = match board.task(id as u64) {
            Some(t) => (
                EditorVm {
                    id,
                    title: t.title.as_str().into(),
                    project: t.project.as_str().into(),
                    priority: t.priority as i32,
                    status: board.column_of(t) as i32,
                    notes: t.notes.as_str().into(),
                    due: t.due.map(dates::input).unwrap_or_default().into(),
                    time: t.due_time.map(|h| h.format("%Hh%M").to_string()).unwrap_or_default().into(),
                    reminder: t.reminder as i32,
                    recurrence: t.recurrence as i32,
                },
                t.steps
                    .iter()
                    .map(|s| StepVm {
                        id: s.id as i32,
                        text: s.text.as_str().into(),
                        kind: s.kind as i32,
                        due: s.due.map(dates::input).unwrap_or_default().into(),
                        done: s.done,
                        contacted: s.contacted.map(dates::input).unwrap_or_default().into(),
                    })
                    .collect(),
            ),
            None => (
                EditorVm {
                    status,
                    due: due.into(),
                    priority: Priority::default() as i32,
                    reminder: Reminder::default() as i32,
                    ..Default::default()
                },
                vec![],
            ),
        };
        drop(board);
        self.main.set_links(model(find_links(&vm.notes)));
        self.main.set_editor(vm.clone());
        self.main.set_editor_steps(model(steps.clone()));
        *self.opened.borrow_mut() = (vm, steps);
        self.main.set_editor_error("".into());
        self.main.set_confirm_discard(false);
        self.main.set_confirm_delete(false);
    }

    fn editor_dirty(&self) -> bool {
        let opened = self.opened.borrow();
        self.main.get_editor() != opened.0
            || self.main.get_editor_steps().iter().ne(opened.1.iter().cloned())
    }

    fn save_editor(&self) {
        match self.read_editor() {
            Ok(task) => {
                self.main.set_editing(false);
                let verb = if task.id == 0 { "Ajout" } else { "Modification" };
                let label = format!("{verb} de « {} »", task.title);
                self.change(|_| label, false, |b| {
                    b.save(task, now());
                });
                self.commit();
            }
            Err(e) => self.main.set_editor_error(e.into()),
        }
    }

    fn read_editor(&self) -> Result<Task, &'static str> {
        let e = self.main.get_editor();
        let today = today();
        let date = |s: &str| match (s.trim().is_empty(), dates::parse(s, today)) {
            (true, _) => Ok(None),
            (_, Some(d)) => Ok(Some(d)),
            _ => Err("Une date n'est pas reconnue. Exemples : demain, lundi, 25/12, +3."),
        };
        if e.title.trim().is_empty() {
            return Err("Il manque un titre.");
        }
        let time = dates::parse_time(&e.time);
        if time.is_none() && !e.time.trim().is_empty() {
            return Err("L'heure n'est pas reconnue. Exemples : 14h30, 9h.");
        }
        let due = date(&e.due)?;
        if time.is_some() && due.is_none() {
            return Err("Une heure est indiquée sans échéance globale.");
        }
        let mut steps = Vec::new();
        for s in self.main.get_editor_steps().iter() {
            let kind = StepKind::from_index(s.kind);
            let contacted = match dates::parse_past(&s.contacted, today) {
                _ if kind != StepKind::Contact || s.contacted.trim().is_empty() => None,
                Some(d) if d <= today => Some(d),
                Some(_) => return Err("La date de prise de contact est dans le futur."),
                None => return Err("Une date de contact n'est pas reconnue. Exemples : hier, lundi, 24/12."),
            };
            let step = Step {
                id: s.id as u64,
                text: s.text.trim().into(),
                kind,
                contacted,
                due: date(&s.due)?,
                done: s.done,
            };
            // Une ligne ajoutée puis laissée vide est ignorée.
            if !step.text.is_empty() || step.due.is_some() {
                steps.push(step);
            }
        }
        let board = self.board.borrow();
        let base = board.task(e.id as u64).cloned().unwrap_or_default();
        let column = board.columns().get(e.status.max(0) as usize).cloned().unwrap_or_default();
        Ok(Task {
            title: e.title.trim().into(),
            project: e.project.trim().into(),
            priority: Priority::from_index(e.priority),
            status: column.status,
            column: if board.linked.is_some() { column.name } else { String::new() },
            notes: e.notes.trim_end().into(),
            due,
            due_time: time,
            reminder: Reminder::from_index(e.reminder),
            recurrence: Recurrence::from_index(e.recurrence),
            steps,
            ..base
        })
    }

    // --- Tâches de fond ---

    fn tick(&self) {
        // Windows remet sa propre couleur quand son thème change.
        self.apply_title_bar();
        let moved = self.remember_widget_rect();
        let new_day = self.today.get() != today();
        self.parked.borrow_mut().0.settings = self.board.borrow().settings.clone();
        let mut archived = false;
        let mut alerts = Vec::new();
        let mut run = |board: &mut Board, slot: usize| {
            archived |= board.archive_old(today());
            alerts.extend(rules::take_due_reminders(board, now()).into_iter().map(|n| (slot, n)));
        };
        run(&mut self.board.borrow_mut(), self.active.get());
        run(&mut self.parked.borrow_mut().0, 1 - self.active.get());
        if moved || archived || !alerts.is_empty() {
            self.persist();
        }
        if archived {
            self.send_notion(0, notion::Cmd::Changed);
        }
        if new_day || archived {
            self.refresh();
        }
        self.send_alerts(alerts);
    }

    /// Bouton d'une notification ; `code` est vide si elle a été cliquée ailleurs.
    fn answer_alert(&self, slot: usize, n: &Notice, code: &str) {
        if !matches!(code, "hour" | "day" | "done" | "contacted") {
            // Il faut voir la tâche : on passe sur son tableau.
            self.show_board(slot);
            if slot != self.active.get() {
                return self.show_main();
            }
        }
        self.on_board(slot, || self.answer(n, code));
    }

    fn answer(&self, n: &Notice, code: &str) {
        let board = self.board.borrow();
        let task = board.task(n.task).filter(|t| !t.archived);
        let step = n.step.as_ref().map(|text| task.and_then(|t| rules::find_step(t, text)));
        let exists = task.is_some();
        drop(board);
        let tomorrow = (today() + Duration::days(1)).and_hms_opt(9, 0, 0).unwrap();
        match (code, step) {
            _ if !exists => self.show_main(),
            ("hour" | "day", _) => {
                let at = if code == "day" { tomorrow } else { now() + Duration::hours(1) };
                self.board.borrow_mut().snooze(n.task, n.step.clone(), at);
            }
            ("done", None) => self.set_status(n.task, Status::Done),
            ("done", Some(Some(i))) => self.toggle_step(n.task, i),
            ("contacted", Some(Some(i))) => self.contact_step(n.task, i),
            // Étape déjà cochée depuis : il n'y a plus rien à faire.
            ("done" | "contacted", _) => {}
            _ => return self.open_editor(n.task as i32, 0, ""),
        }
        self.commit();
    }

    fn send_alerts(&self, alerts: Vec<(usize, Notice)>) {
        let mut result = Ok(());
        if alerts.len() > 3 {
            // Après une absence, un seul résumé plutôt qu'une rafale.
            let titles: Vec<&str> = alerts.iter().take(3).map(|(_, a)| a.title.as_str()).collect();
            let body = format!("{}…", titles.join(", "));
            result = win::notify(&format!("{} rappels", alerts.len()), &body, &[], |_| on_ui(|a| a.show_main()));
        } else {
            for (slot, n) in alerts {
                let first: &[(&str, &str)] = match (n.contact, &n.step) {
                    (Contact::ToReach, _) => &[("Contacté", "contacted")],
                    (Contact::ToChase | Contact::Waiting, _) => &[("Réponse reçue", "done"), ("Relancé", "contacted")],
                    (_, Some(_)) => &[("Étape faite", "done")],
                    _ => &[("Terminé", "done")],
                };
                let buttons = [first, &[("Dans 1 h", "hour"), ("Demain", "day")]].concat();
                let (title, body) = (n.title.clone(), n.body.clone());
                result = result.and(win::notify(&title, &body, &buttons, move |code| {
                    let n = n.clone();
                    on_ui(move |a| a.answer_alert(slot, &n, &code));
                }));
            }
        }
        if let Err(e) = result {
            self.main.set_notice(format!("Notification impossible : {e}").into());
        }
    }

    fn quit(&self) {
        if self.remember_widget_rect() {
            self.persist();
        }
        let _ = slint::quit_event_loop();
    }
}

fn title_of(b: &Board, id: u64) -> &str {
    b.task(id).map_or("", |t| &t.title)
}

/// Une échéance dans la vue semaine.
fn agenda_entry(d: &rules::Deadline, t: &Task, today: NaiveDate) -> AgendaVm {
    let late = d.date.filter(|x| *x < today).map(|x| format!("{} j de retard", (today - x).num_days()));
    let tag = match d.contact {
        Contact::ToReach => "à contacter".to_string(),
        Contact::Waiting => "relance".into(),
        Contact::ToChase => "à relancer".into(),
        Contact::No => t
            .due_time
            .filter(|_| d.step.is_none())
            .map(|h| h.format("%Hh%M").to_string())
            .or(late)
            .unwrap_or_default(),
    };
    AgendaVm {
        id: t.id as i32,
        step: d.step.map_or(-1, |i| i as i32),
        title: if d.step.is_some() { d.name.as_str().into() } else { t.title.as_str().into() },
        detail: if d.step.is_some() { t.title.as_str().into() } else { t.project.as_str().into() },
        tag: tag.into(),
        level: d.level as i32,
        priority: t.priority as i32,
    }
}

fn push(shown: &RefCell<Shown>, columns: Shown, logic: &Logic) {
    let mut shown = shown.borrow_mut();
    let vm = |i: usize| {
        let (rank, name, rows) = &columns[i];
        let cards = rows.iter().map(|r| CardVm { deadlines: model(r.deadlines.clone()), ..r.card.clone() }).collect();
        ColumnVm { name: name.as_str().into(), rank: *rank as i32, cards: model(cards) }
    };
    let old = logic.get_columns();
    if old.row_count() == columns.len() && shown.len() == columns.len() {
        // Ligne par ligne, pour garder la position de défilement des colonnes intactes.
        for i in 0..columns.len() {
            if shown[i] != columns[i] {
                old.set_row_data(i, vm(i));
            }
        }
    } else {
        logic.set_columns(model((0..columns.len()).map(vm).collect()));
    }
    *shown = columns;
}

fn month_days(year: i32, month: i32) -> Vec<DayVm> {
    let Some(first) = NaiveDate::from_ymd_opt(year, month as u32, 1) else { return vec![] };
    let start = first - Duration::days(first.weekday().num_days_from_monday() as i64);
    (0..42)
        .map(|i| {
            let d = start + Duration::days(i);
            DayVm {
                day: d.day() as i32,
                value: dates::input(d).into(),
                in_month: d.month() == first.month(),
                today: d == today(),
            }
        })
        .collect()
}

fn date_hint(text: &str) -> HintVm {
    if text.trim().is_empty() {
        return HintVm { valid: true, ..Default::default() };
    }
    match dates::parse(text, today()) {
        Some(d) => {
            let (rel, date) = (dates::relative(d, today()), dates::short(d, today()));
            let text = if rel == date { date } else { format!("{date} ({rel})") };
            HintVm { text: text.into(), valid: true, level: 0 }
        }
        None => HintVm { text: "Date non reconnue".into(), valid: false, level: 0 },
    }
}

fn step_hint(kind: i32, due: &str, task_due: &str, contacted: &str, reply_days: i64) -> HintVm {
    if StepKind::from_index(kind) == StepKind::Contact && !contacted.trim().is_empty() {
        return match dates::parse_past(contacted, today()) {
            Some(d) if d <= today() => {
                let chase = dates::short(d + Duration::days(reply_days), today());
                HintVm { text: format!("Sans réponse, relance le {chase}").into(), valid: true, level: 0 }
            }
            Some(_) => HintVm { text: "Date de contact dans le futur".into(), valid: false, level: 0 },
            None => HintVm { text: "Date de contact non reconnue".into(), valid: false, level: 0 },
        };
    }
    let own = date_hint(due);
    if !own.valid || StepKind::from_index(kind) != StepKind::Contact {
        return own;
    }
    let (step_due, task_due) = (dates::parse(due, today()), dates::parse(task_due, today()));
    let level = rules::contact_level(step_due, task_due, today(), reply_days);
    let name = ["", "basse", "moyenne", "haute", "critique"][level as usize];
    let mut text = format!("Criticité {name}");
    if let Some(d) = task_due {
        let by = dates::short(rules::contact_by(d, reply_days), today());
        text += &format!(" · à contacter avant {by} pour laisser {reply_days} j de réponse");
    }
    if !own.text.is_empty() {
        text = format!("{} · {text}", own.text);
    }
    HintVm { text: text.into(), valid: true, level: level as i32 }
}

/// Branche les rappels communs aux deux fenêtres.
fn wire_logic(logic: &Logic, app: &Rc<App>, widget: bool) {
    logic.on_drag_data(|id| {
        let mut data = slint::DataTransfer::default();
        data.set_user_data(Rc::new(id));
        data
    });
    let a = app.clone();
    let shift = move |id: i32, column: i32| {
        a.move_to(id as u64, column as usize);
        // Différé : la carte déplacée est encore en train de traiter le clic.
        on_ui(|app| app.commit());
    };
    let drop_shift = shift.clone();
    logic.on_drop(move |data, status| {
        if let Some(id) = data.user_data().and_then(|d| d.downcast::<i32>().ok()) {
            drop_shift(*id, status);
        }
    });
    logic.on_move(shift);
    let a = app.clone();
    logic.on_check(move |id| {
        a.check(id as u64);
        on_ui(|a| a.commit());
    });
    // Différé : le sélecteur est encore en train de traiter le clic.
    logic.on_show_board(|slot| {
        on_ui(move |a| {
            a.show_board(slot as usize);
            // Le sélecteur revient en arrière si le changement a été refusé.
            a.refresh_boards();
        })
    });
    let a = app.clone();
    logic.on_open(move |id| a.open_editor(id, 0, ""));
    let a = app.clone();
    logic.on_create(move |status| a.open_editor(0, status, ""));
    let a = app.clone();
    logic.on_create_on(move |due| a.open_editor(0, 0, &due));
    let a = app.clone();
    logic.on_toggle_step(move |id, step| {
        a.toggle_step(id as u64, step as usize);
        on_ui(|a| a.commit());
    });
    let a = app.clone();
    logic.on_contact_step(move |id, step| {
        a.contact_step(id as u64, step as usize);
        on_ui(|a| a.commit());
    });
    let a = app.clone();
    logic.on_expand(move |id| {
        let key = (widget, id as u64);
        let mut set = a.expanded.borrow_mut();
        if !set.remove(&key) {
            set.insert(key);
        }
        on_ui(|a| a.refresh());
    });
    let a = app.clone();
    logic.on_undo(move || a.undo(false));

    logic.on_date_hint(|s| date_hint(&s));
    logic.on_time_valid(|s| s.trim().is_empty() || dates::parse_time(&s).is_some());
    let a = app.clone();
    logic.on_step_hint(move |k, due, task, contacted| step_hint(k, &due, &task, &contacted, a.board.borrow().settings.reply_days));
    logic.on_month_days(|y, m| model(month_days(y, m)));
    logic.on_month_title(|y, m| dates::month_title(y, m as u32).into());
    logic.on_date_in(|n| dates::input(today() + Duration::days(n as i64)).into());
    logic.on_date_year(|s| dates::parse(&s, today()).unwrap_or(today()).year());
    logic.on_date_month(|s| dates::parse(&s, today()).unwrap_or(today()).month() as i32);
}

fn wire(app: &Rc<App>) {
    wire_logic(&app.main.global::<Logic>(), app, false);
    wire_logic(&app.widget.global::<Logic>(), app, true);
    for logic in [app.main.global::<Logic>(), app.quick.global::<Logic>()] {
        let a = app.clone();
        logic.on_quick_hint(move |s| quick::describe(&a.parse_quick(&s), now()).into());
    }

    /// `on!(cible, on_x, |app, arg| ...)` : clone l'app pour chaque rappel.
    macro_rules! on {
        ($target:expr, $method:ident, |$a:ident $(, $arg:ident)*| $body:expr) => {{
            let $a = app.clone();
            $target.$method(move |$($arg),*| { $body; });
        }};
    }
    let m = &app.main;
    on!(m, on_filters_changed, |a| a.refresh());
    on!(m, on_quick_add, |a, text| a.add_quick(&text));
    on!(m, on_redo, |a| a.undo(true));
    on!(m, on_week_shift, |a, n| {
        a.week.set(if n == 0 { 0 } else { a.week.get() + n as i64 });
        a.refresh_week();
    });
    on!(app.quick, on_submit, |a, text| {
        a.add_quick(&text);
        let _ = a.quick.hide();
    });
    on!(app.quick, on_cancel, |a| {
        let _ = a.quick.hide();
    });
    on!(m, on_editor_save, |a| a.save_editor());
    on!(m, on_editor_cancel, |a| {
        if a.editor_dirty() { a.main.set_confirm_discard(true) } else { a.main.set_editing(false) }
    });
    on!(m, on_editor_discard, |a| a.main.set_editing(false));
    on!(m, on_editor_keep, |a| a.main.set_confirm_discard(false));
    on!(m, on_editor_delete, |a| {
        let id = a.main.get_editor().id as u64;
        a.main.set_editing(false);
        a.change(|b| format!("Suppression de « {} »", title_of(b, id)), true, |b| b.delete(id));
        a.commit();
    });
    on!(m, on_add_step, |a| {
        if let Some(steps) = a.main.get_editor_steps().as_any().downcast_ref::<VecModel<StepVm>>() {
            steps.push(StepVm::default());
        }
    });
    on!(m, on_remove_step, |a, i| {
        if let Some(steps) = a.main.get_editor_steps().as_any().downcast_ref::<VecModel<StepVm>>() {
            steps.remove(i as usize);
        }
    });
    on!(m, on_notes_edited, |a, text| a.main.set_links(model(find_links(&text))));
    m.on_open_link(|l| {
        if l.starts_with("http://") || l.starts_with("https://") {
            win::open(&l);
        }
    });
    on!(m, on_archive_search_changed, |a| a.refresh_archives());
    on!(m, on_restore, |a, id| {
        a.change(|b| format!("Restauration de « {} »", title_of(b, id as u64)), true, |b| b.restore(id as u64, now()));
        on_ui(|a| a.commit());
    });
    on!(m, on_delete_archived, |a, id| {
        a.change(|b| format!("Suppression de « {} »", title_of(b, id as u64)), true, |b| b.delete(id as u64));
        on_ui(|a| a.commit());
    });
    on!(m, on_settings_changed, |a| a.settings_changed());
    on!(m, on_notion_connect, |a, token| a.send_notion(0, notion::Cmd::Connect(token.into())));
    on!(m, on_notion_disconnect, |a| a.send_notion(0, notion::Cmd::Disconnect));
    on!(m, on_notion_sync, |a| a.send_notion(0, notion::Cmd::Now));
    on!(m, on_second_open, |a, link, token| a.send_notion(1, notion::Cmd::Open(link.into(), token.into())));
    on!(m, on_second_remove, |a| a.send_notion(1, notion::Cmd::Disconnect));
    on!(m, on_second_sync, |a| a.send_notion(1, notion::Cmd::Now));
    on!(m, on_open_data_folder, |a| win::open(&a.stores[0].dir.display().to_string()));
    let a = app.clone();
    m.window().on_close_requested(move || {
        a.main_position.set(Some(a.main.window().position()));
        slint::CloseRequestResponse::HideWindow
    });

    on!(app.widget, on_open_main, |a| a.show_main());
    on!(app.widget, on_theme_changed, |a| a.apply_look());
    let look = m.global::<Look>();
    on!(look, on_changed_by_user, |a| a.look_changed());
    on!(look, on_reset, |a| {
        a.board.borrow_mut().settings.look = Default::default();
        a.load_settings();
        a.refresh();
        a.persist();
    });
    app.widget.window().on_close_requested(|| slint::CloseRequestResponse::KeepWindowShown);

    on!(app.tray, on_open, |a| a.show_main());
    on!(app.tray, on_new_task, |a| a.open_editor(0, 0, ""));
    on!(app.tray, on_toggle_widget, |a| {
        a.main.set_widget_visible(!a.main.get_widget_visible());
        a.settings_changed();
    });
    on!(app.tray, on_switch_board, |a| a.show_board(1 - a.active.get()));
    on!(app.tray, on_quit, |a| a.quit());
}

fn run() -> Result<(), String> {
    let custom = std::env::var_os("TABLEAU_DATA").map(PathBuf::from);
    let real = custom.is_none();
    let dir = match custom {
        Some(d) => d,
        None => PathBuf::from(std::env::var_os("APPDATA").ok_or("APPDATA introuvable")?).join("Tableau"),
    };
    if !win::single_instance(if real { "main" } else { "test" }, || on_ui(|a| a.show_main())) {
        return Ok(());
    }

    let stores = [Store { dir: dir.clone(), name: "tableau" }, Store { dir: dir.clone(), name: SECOND }];
    let load = |s: &Store| s.load().map_err(|e| format!("Impossible de lire {} : {e}", s.dir.display()));
    let (mut board, notice) = load(&stores[0])?;
    let (mut second, second_notice) = load(&stores[1])?;
    let notice = notice.or(second_notice);
    board.archive_old(today());
    board.assign_step_ids();
    second.settings = board.settings.clone();
    second.archive_old(today());

    let err = |e: slint::PlatformError| e.to_string();
    let (notion, commands) = std::sync::mpsc::channel();
    let (notion_second, commands_second) = std::sync::mpsc::channel();
    let app = Rc::new(App {
        notion: [notion, notion_second],
        board: RefCell::new(board),
        parked: RefCell::new((second, History::default())),
        active: Cell::new(0),
        editor_board: Cell::new(0),
        stores,
        real,
        main: MainWindow::new().map_err(err)?,
        widget: WidgetWindow::new().map_err(err)?,
        quick: QuickWindow::new().map_err(err)?,
        tray: Tray::new().map_err(err)?,
        history: Default::default(),
        expanded: Default::default(),
        week: Cell::new(0),
        opened: Default::default(),
        shown_main: Default::default(),
        shown_widget: Default::default(),
        main_position: Cell::new(None),
        look_timer: Timer::default(),
        today: Cell::new(today()),
        timers: Default::default(),
    });
    APP.with(|a| *a.borrow_mut() = Some(app.clone()));

    if real {
        let icon = dir.join("tableau.png");
        let _ = std::fs::write(&icon, include_bytes!("../assets/tableau.png"));
        win::register_notifications(&icon);
        // Réécrit à chaque lancement : le chemin suit l'exécutable s'il est déplacé.
        let autostart = app.board.borrow().settings.autostart;
        if autostart {
            win::set_autostart(true);
        }
    }

    let hotkeys = GlobalHotKeyManager::new().ok();
    let hotkey = HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyT);
    let quick_key = HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyN);
    let register = |key: HotKey, name: &str| -> SharedString {
        let free = hotkeys.as_ref().is_some_and(|m| m.register(key).is_ok());
        if free { name.into() } else { format!("{name} (déjà pris par une autre application)").into() }
    };
    app.main.set_shortcut_text(register(hotkey, "Ctrl + Alt + T"));
    app.main.set_quick_shortcut_text(register(quick_key, "Ctrl + Alt + N"));
    let quick_id = quick_key.id();
    GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
        if e.state() == HotKeyState::Pressed {
            let quick = e.id() == quick_id;
            on_ui(move |a| if quick { a.toggle_quick() } else { a.toggle_main() });
        }
    }));

    if app.board.borrow().settings.show_second && app.parked.borrow().0.linked.is_some() {
        app.swap();
    }
    app.main.set_filter_projects(model(vec!["Tous les projets".into()]));
    app.main.set_notice(notice.unwrap_or_default().into());
    app.load_settings();
    wire(&app);
    app.commit();
    app.tray.show().map_err(err)?;
    app.apply_widget();
    app.show_main();
    win::watch_desktop();
    notion::start(0, dir.clone(), real, commands);
    notion::start(1, dir, real, commands_second);

    let timer = Timer::default();
    timer.start(TimerMode::Repeated, std::time::Duration::from_secs(20), || on_ui(|a| a.tick()));
    app.timers.borrow_mut().push(timer);
    Timer::single_shot(std::time::Duration::from_secs(2), || on_ui(|a| a.tick()));

    slint::run_event_loop_until_quit().map_err(err)?;
    app.timers.borrow_mut().clear();
    APP.with(|a| a.borrow_mut().take());
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        win::fatal(&e);
        std::process::exit(1);
    }
}
