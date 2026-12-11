use gtk::prelude::*;
use gtk::{gdk, CssProvider, StyleContext};

const CSS: &str = r#"
window {
    background-color: #eef1f5;
    color: #263445;
    font-family: "Sans";
    font-size: 10pt;
}

.app-title {
    color: #243b53;
    font-size: 19pt;
    font-weight: bold;
    padding: 8px;
}

frame.panel {
    background-color: #ffffff;
    border: 1px solid #d8e0e9;
    border-radius: 9px;
    padding: 10px;
}

frame.panel > label {
    color: #344e68;
    font-weight: bold;
}

button {
    border-radius: 6px;
    padding: 6px 12px;
}

list {
    background-color: #ffffff;
}

list row {
    padding: 2px;
    border-bottom: 1px solid #edf1f6;
}

list row:selected {
    background-color: #d6e4f5;
    color: #1b3a5c;
}

radiobutton {
    padding: 2px;
}

.status-bar {
    background-color: #dce5ef;
    color: #334e68;
    border-radius: 5px;
    padding: 8px;
}

.status-bar.error {
    background-color: #f8d7da;
    color: #842029;
}
"#;

pub fn apply() {
    let provider = CssProvider::new();
    if let Err(error) = provider.load_from_data(CSS.as_bytes()) {
        eprintln!("Erro ao carregar o tema GTK: {}", error);
        return;
    }
    if let Some(screen) = gdk::Screen::default() {
        StyleContext::add_provider_for_screen(
            &screen,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}