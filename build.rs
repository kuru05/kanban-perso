fn main() {
    let config = slint_build::CompilerConfiguration::new().with_style("fluent".into());
    slint_build::compile_with_config("ui/app.slint", config).expect("compilation Slint");

    println!("cargo:rerun-if-changed=assets/tableau.ico");
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/tableau.ico");
    res.set("ProductName", "Tableau");
    res.set("FileDescription", "Tableau");
    res.compile().expect("ressources Windows");
}
