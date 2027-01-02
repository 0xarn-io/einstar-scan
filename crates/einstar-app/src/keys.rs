//! Every key and every move of the mouse the window knows, for its page in Preferences and for the
//! search. What a key does is decided where it is read; a new one gets its row here as well.

/// What the window calls it, if it is a button too, the keys, and what they do.
pub type Row = (&'static str, &'static [&'static str], &'static str);

/// Where they work, and which there are.
pub const ALL: [(&str, &str, &[Row]); 8] = [
    (
        "mouse",
        "3D view",
        &[
            ("", &["Left drag"], "Turn"),
            ("", &["Right drag"], "Turn, also while you cut or choose"),
            ("", &["Alt", "Left drag"], "Turn, whatever tool is in hand"),
            ("", &["Middle drag"], "Move"),
            ("", &["Shift", "Left drag"], "Move"),
            ("", &["Wheel"], "Zoom to the pointer"),
            ("", &["Double click"], "Back to the first view"),
            ("", &["Home"], "Back to the first view"),
            ("", &["End"], "Show everything from where you look now"),
            ("", &["← → ↑ ↓"], "Turn a little"),
            ("", &["Esc"], "Put the tool away"),
        ],
    ),
    (
        "everywhere",
        "In all workspaces",
        &[
            ("search", &["Ctrl", "K"], "Find a button or a command by a few words"),
            ("open", &["Ctrl", "O"], "Open a saved scan"),
            ("save", &["Ctrl", "S"], "Save the model"),
            ("save file", &["Ctrl", "Shift", "S"], "Save the project, or the scan, as one file"),
            ("preferences", &["Ctrl", ","], "Preferences"),
            ("assistant", &["Ctrl", "Shift", "A"], "Open or close the assistant"),
            ("", &["Ctrl", "+"], "Larger window contents"),
            ("", &["Ctrl", "-"], "Smaller window contents"),
            ("", &["Ctrl", "0"], "Window contents in their usual size"),
            ("", &["F12"], "Show how long drawing takes"),
        ],
    ),
    ("scanning", "Scanning", &[("scan", &["Space"], "Scan or pause")]),
    (
        "processing",
        "Processing",
        &[
            ("uncut", &["Ctrl", "Z"], "Undo the last cut"),
            ("", &["Enter"], "Cut along the outline that was drawn"),
            ("", &["Backspace"], "Take back the last corner of a polygon"),
            ("", &["Esc"], "Drop the outline"),
        ],
    ),
    (
        "position",
        "Processing, Move and Turn",
        &[
            ("", &["Left drag"], "On an arrow or a ring: move or turn the scan"),
            ("", &["Ctrl", "Left drag"], "To whole mm and to 15°"),
            ("", &["Esc"], "Put it back where it was"),
        ],
    ),
    (
        "edit",
        "Processing, editing the mesh",
        &[
            ("mesh undo", &["Ctrl", "Z"], "Undo the last edit"),
            ("mesh redo", &["Ctrl", "Y"], "Do the edit again"),
            ("", &["Ctrl", "Shift", "Z"], "Do the edit again"),
            ("mesh delete", &["Delete"], "Delete what is chosen"),
            ("", &["Ctrl", "Left drag"], "Take away from what is chosen"),
            ("", &["["], "Smaller brush"),
            ("", &["]"], "Larger brush"),
        ],
    ),
    (
        "assistant",
        "Assistant",
        &[("", &["Enter"], "Send"), ("", &["Shift", "Enter"], "New line"), ("", &["Esc"], "Stop the answer")],
    ),
    (
        "search",
        "Search",
        &[("", &["↑ ↓"], "Choose a line"), ("", &["Enter"], "Press it"), ("", &["Tab"], "Fill in its name"), ("", &["Esc"], "Close")],
    ),
];

/// The keys of a button, such as Ctrl+O; empty when it has none.
pub fn of(id: &str) -> String {
    let rows = ALL.iter().flat_map(|a| a.2);
    rows.filter(|r| !id.is_empty() && r.0 == id).map(|r| r.1.join("+")).next().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_button_has_its_keys() {
        assert_eq!((of("open"), of("mesh delete"), of("grid"), of("")), ("Ctrl+O".into(), "Delete".into(), String::new(), String::new()));
    }
}
