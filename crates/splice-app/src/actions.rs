//! Commands, their keys, the macOS menu bar and the command menu's list.
//!
//! Chords with Cmd work everywhere ("Splice" context). Bare keys (space, S,
//! arrows, Delete) only apply in the workspace, so they never fire while the
//! command menu is taking typed text.

use gpui::{Action, App, KeyBinding, Menu, MenuItem, SystemMenuType, actions};

actions!(
    splice,
    [
        NewProject,
        Open,
        Save,
        SaveAs,
        Import,
        Export,
        ExportDraft,
        Versions,
        Undo,
        Redo,
        Split,
        Delete,
        RippleDelete,
        Duplicate,
        SelectAll,
        Deselect,
        PlayPause,
        StepBack,
        StepForward,
        JumpBack,
        JumpForward,
        GoStart,
        GoEnd,
        ZoomIn,
        ZoomOut,
        ZoomFit,
        CommandMenu,
        CycleAspect,
        ToggleMute,
        ToggleHide,
        RevealProject,
        ToggleMedia,
        AskAgent,
        ToggleInspector,
        AddText,
        ChooseFont,
        ToggleStory,
        AddBeat,
        AddCue,
        CopyShotList,
        LoadScript,
        CutToScript,
        RecordScreen,
        PasteReference,
        MakeSymbol,
        BreakApart,
        AddTransition,
        FreezeFrame,
        ReverseClip,
        AddKeyframe,
        AddCaptions,
        ShowSymbols,
        ShowMedia,
        ShowTextStyles,
        ShowColours,
        TextSelectAll,
        TextPaste,
        TextDone,
        ResetLayout,
        Minimize,
        ZoomWindow,
        ToggleFullScreen,
        HideApp,
        HideOthers,
        Quit,
    ]
);

/// Runs a plugin's command (`editor::plugin`): starting one of its documents,
/// or one of its own.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = splice, no_json)]
pub struct PluginCommand {
    pub plugin: &'static str,
    pub command: &'static str,
}

pub fn bind(cx: &mut App) {
    const G: Option<&str> = Some("Splice");
    // Bare keys stay out of text fields, which take typing.
    const W: Option<&str> = Some("Workspace && !TextField");
    const T: Option<&str> = Some("TextField");
    let bindings = [
        KeyBinding::new("cmd-n", NewProject, G),
        KeyBinding::new("cmd-o", Open, G),
        KeyBinding::new("cmd-s", Save, G),
        KeyBinding::new("cmd-shift-s", SaveAs, G),
        KeyBinding::new("cmd-i", Import, G),
        KeyBinding::new("cmd-e", Export, G),
        KeyBinding::new("cmd-shift-e", ExportDraft, G),
        KeyBinding::new("cmd-shift-h", Versions, G),
        KeyBinding::new("cmd-z", Undo, G),
        KeyBinding::new("cmd-shift-z", Redo, G),
        KeyBinding::new("cmd-b", Split, G),
        KeyBinding::new("cmd-d", Duplicate, G),
        KeyBinding::new("cmd-a", SelectAll, G),
        KeyBinding::new("cmd-=", ZoomIn, G),
        KeyBinding::new("cmd-+", ZoomIn, G),
        KeyBinding::new("cmd--", ZoomOut, G),
        KeyBinding::new("cmd-0", ZoomFit, G),
        KeyBinding::new("cmd-/", CommandMenu, G),
        KeyBinding::new("f1", CommandMenu, G),
        KeyBinding::new("cmd-q", Quit, G),
        KeyBinding::new("cmd-1", ToggleMedia, G),
        KeyBinding::new("cmd-shift-a", AskAgent, G),
        KeyBinding::new("cmd-2", ToggleInspector, G),
        KeyBinding::new("cmd-t", AddText, G),
        KeyBinding::new("cmd-3", ToggleStory, G),
        KeyBinding::new("cmd-shift-r", RecordScreen, G),
        KeyBinding::new("cmd-alt-k", MakeSymbol, G),
        KeyBinding::new("cmd-alt-b", BreakApart, G),
        KeyBinding::new("cmd-shift-t", AddTransition, G),
        KeyBinding::new("alt-f", FreezeFrame, W),
        KeyBinding::new("alt-k", AddKeyframe, W),
        KeyBinding::new("b", AddBeat, W),
        KeyBinding::new("c", AddCue, W),
        KeyBinding::new("cmd-v", PasteReference, W),
        KeyBinding::new("t", AddText, W),
        KeyBinding::new("cmd-a", TextSelectAll, T),
        KeyBinding::new("cmd-v", TextPaste, T),
        KeyBinding::new("cmd-enter", TextDone, T),
        KeyBinding::new("cmd-m", Minimize, G),
        KeyBinding::new("ctrl-cmd-f", ToggleFullScreen, G),
        KeyBinding::new("cmd-h", HideApp, G),
        KeyBinding::new("cmd-alt-h", HideOthers, G),
        KeyBinding::new("space", PlayPause, W),
        KeyBinding::new("k", PlayPause, W),
        KeyBinding::new("s", Split, W),
        KeyBinding::new("backspace", Delete, W),
        KeyBinding::new("delete", Delete, W),
        KeyBinding::new("shift-backspace", RippleDelete, W),
        KeyBinding::new("shift-delete", RippleDelete, W),
        KeyBinding::new("escape", Deselect, W),
        KeyBinding::new("left", StepBack, W),
        KeyBinding::new("right", StepForward, W),
        KeyBinding::new("shift-left", JumpBack, W),
        KeyBinding::new("shift-right", JumpForward, W),
        KeyBinding::new("j", JumpBack, W),
        KeyBinding::new("l", JumpForward, W),
        KeyBinding::new("home", GoStart, W),
        KeyBinding::new("end", GoEnd, W),
        KeyBinding::new("up", GoStart, W),
        KeyBinding::new("down", GoEnd, W),
        KeyBinding::new("=", ZoomIn, W),
        KeyBinding::new("-", ZoomOut, W),
        KeyBinding::new("m", ToggleMute, W),
        KeyBinding::new("h", ToggleHide, W),
    ];
    #[cfg(target_os = "macos")]
    cx.bind_keys(bindings);
    #[cfg(not(target_os = "macos"))]
    bind_here(bindings, cx);
}

/// The same chords with Ctrl in the place of Cmd; what other systems
/// expect beside them; and none for hiding, which only a Mac does.
#[cfg(not(target_os = "macos"))]
fn bind_here(bindings: impl IntoIterator<Item = KeyBinding>, cx: &mut App) {
    const G: Option<&str> = Some("Splice");
    cx.bind_keys(bindings.into_iter().filter_map(|b| {
        if b.action().as_any().is::<HideApp>() || b.action().as_any().is::<HideOthers>() {
            return None;
        }
        let keys: Vec<String> = b
            .keystrokes()
            .iter()
            .map(|k| {
                crate::platform::keystroke(&k.inner().unparse()).map_or_else(|_| k.inner().unparse(), |k| k.unparse())
            })
            .collect();
        KeyBinding::load(
            &keys.join(" "),
            b.action().boxed_clone(),
            b.predicate(),
            false,
            None,
            &gpui::DummyKeyboardMapper,
        )
        .ok()
    }));
    cx.bind_keys([
        KeyBinding::new("ctrl-y", Redo, G),
        KeyBinding::new("alt-enter", ToggleFullScreen, G),
    ]);
}

pub fn menus() -> Vec<Menu> {
    let mut menus = own_menus();
    // What plugins add goes in File, after what Splice adds itself.
    if let Some(file) = menus.iter_mut().find(|m| m.name == "File")
        && let Some(at) = file
            .items
            .iter()
            .position(|i| matches!(i, MenuItem::Action { action, .. } if action.as_any().is::<AddText>()))
    {
        let items = crate::editor::plugin::commands()
            .into_iter()
            .map(|(plugin, command, label)| {
                // Menus say "New Score", as the rest of this one does.
                let name = crate::editor::plugin::find(plugin).map_or("", |p| p.name());
                let label = match command {
                    crate::editor::plugin::MAKE => format!("New {name}"),
                    _ => label.to_string(),
                };
                MenuItem::action(label, PluginCommand { plugin, command })
            });
        file.items.splice(at + 1..at + 1, items);
    }
    menus
}

fn own_menus() -> Vec<Menu> {
    vec![
        Menu {
            name: "Splice".into(),
            items: vec![
                MenuItem::action("Command Menu", CommandMenu),
                MenuItem::action("Ask the Assistant…", AskAgent),
                MenuItem::separator(),
                MenuItem::os_submenu("Services", SystemMenuType::Services),
                MenuItem::separator(),
                MenuItem::action("Hide Splice", HideApp),
                MenuItem::action("Hide Others", HideOthers),
                MenuItem::separator(),
                MenuItem::action("Quit Splice", Quit),
            ],
        },
        Menu {
            name: "File".into(),
            items: vec![
                MenuItem::action("New Project", NewProject),
                MenuItem::action("Open…", Open),
                MenuItem::separator(),
                MenuItem::action("Import Media…", Import),
                MenuItem::action("Add Text", AddText),
                MenuItem::separator(),
                MenuItem::action("Load Script…", LoadScript),
                MenuItem::action("Record Screen…", RecordScreen),
                MenuItem::separator(),
                MenuItem::action("Save Version", Save),
                MenuItem::action("Save As…", SaveAs),
                MenuItem::action("Versions…", Versions),
                MenuItem::action(crate::platform::SHOW_PROJECT, RevealProject),
                MenuItem::separator(),
                MenuItem::action("Export Movie…", Export),
                MenuItem::action("Export Draft…", ExportDraft),
            ],
        },
        Menu {
            name: "Edit".into(),
            items: vec![
                MenuItem::action("Undo", Undo),
                MenuItem::action("Redo", Redo),
                MenuItem::separator(),
                MenuItem::action("Split at Playhead", Split),
                MenuItem::action("Delete", Delete),
                MenuItem::action("Ripple Delete", RippleDelete),
                MenuItem::action("Duplicate", Duplicate),
                MenuItem::separator(),
                MenuItem::action("Add Transition", AddTransition),
                MenuItem::action("Freeze Frame", FreezeFrame),
                MenuItem::action("Play Backwards", ReverseClip),
                MenuItem::action("Add Keyframe", AddKeyframe),
                MenuItem::action("Add Captions from Speech", AddCaptions),
                MenuItem::separator(),
                MenuItem::action("Make Symbol…", MakeSymbol),
                MenuItem::action("Break Symbol Apart", BreakApart),
                MenuItem::separator(),
                MenuItem::action("Select All", SelectAll),
                MenuItem::action("Deselect", Deselect),
                MenuItem::separator(),
                MenuItem::action("Mute Track", ToggleMute),
                MenuItem::action("Hide Track", ToggleHide),
                MenuItem::action("Change Canvas Shape", CycleAspect),
            ],
        },
        Menu {
            name: "View".into(),
            items: vec![
                MenuItem::action("Zoom In", ZoomIn),
                MenuItem::action("Zoom Out", ZoomOut),
                MenuItem::action("Zoom to Fit", ZoomFit),
                MenuItem::separator(),
                MenuItem::action("Show / Hide Media", ToggleMedia),
                MenuItem::action("Show / Hide Inspector", ToggleInspector),
                MenuItem::action("Edit / Story", ToggleStory),
                MenuItem::action("Reset Layout", ResetLayout),
                MenuItem::separator(),
                MenuItem::action("Enter / Exit Full Screen", ToggleFullScreen),
            ],
        },
        Menu {
            name: "Playback".into(),
            items: vec![
                MenuItem::action("Play / Pause", PlayPause),
                MenuItem::separator(),
                MenuItem::action("Back One Frame", StepBack),
                MenuItem::action("Forward One Frame", StepForward),
                MenuItem::action("Back One Second", JumpBack),
                MenuItem::action("Forward One Second", JumpForward),
                MenuItem::separator(),
                MenuItem::action("Go to Start", GoStart),
                MenuItem::action("Go to End", GoEnd),
            ],
        },
        Menu {
            name: "Window".into(),
            items: vec![
                MenuItem::action("Minimize", Minimize),
                MenuItem::action("Zoom", ZoomWindow),
                MenuItem::separator(),
                MenuItem::action("Enter / Exit Full Screen", ToggleFullScreen),
            ],
        },
    ]
}

/// Everything the command menu lists: label, keys, action.
pub fn commands() -> Vec<(&'static str, &'static str, Box<dyn Action>)> {
    let mut all = own_commands();
    all.extend(
        crate::editor::plugin::commands()
            .into_iter()
            .map(|(plugin, command, label)| {
                (
                    label,
                    "",
                    Box::new(PluginCommand { plugin, command }) as Box<dyn Action>,
                )
            }),
    );
    all
}

fn own_commands() -> Vec<(&'static str, &'static str, Box<dyn Action>)> {
    vec![
        ("Ask the assistant", "⇧⌘A", Box::new(AskAgent)),
        ("Play / pause", "Space", Box::new(PlayPause)),
        ("Split at playhead", "S  ⌘B", Box::new(Split)),
        ("Delete selection", "⌫", Box::new(Delete)),
        ("Ripple delete (close the gap)", "⇧⌫", Box::new(RippleDelete)),
        ("Duplicate selection", "⌘D", Box::new(Duplicate)),
        ("Select all clips", "⌘A", Box::new(SelectAll)),
        ("Deselect", "Esc", Box::new(Deselect)),
        ("Undo", "⌘Z", Box::new(Undo)),
        ("Redo", "⇧⌘Z", Box::new(Redo)),
        ("Import media", "⌘I", Box::new(Import)),
        ("Export movie", "⌘E", Box::new(Export)),
        ("Export draft (fast, smaller)", "⇧⌘E", Box::new(ExportDraft)),
        ("Save version", "⌘S", Box::new(Save)),
        ("Save as", "⇧⌘S", Box::new(SaveAs)),
        ("Versions", "⇧⌘H", Box::new(Versions)),
        ("Open project", "⌘O", Box::new(Open)),
        ("New project", "⌘N", Box::new(NewProject)),
        (crate::platform::SHOW_PROJECT_COMMAND, "", Box::new(RevealProject)),
        ("Back one frame", "←", Box::new(StepBack)),
        ("Forward one frame", "→", Box::new(StepForward)),
        ("Back one second", "⇧←  J", Box::new(JumpBack)),
        ("Forward one second", "⇧→  L", Box::new(JumpForward)),
        ("Go to start", "Home  ↑", Box::new(GoStart)),
        ("Go to end", "End  ↓", Box::new(GoEnd)),
        ("Zoom in", "⌘=", Box::new(ZoomIn)),
        ("Zoom out", "⌘-", Box::new(ZoomOut)),
        ("Zoom to fit", "⌘0", Box::new(ZoomFit)),
        ("Mute the selection's track", "M", Box::new(ToggleMute)),
        ("Hide the selection's track", "H", Box::new(ToggleHide)),
        ("Change canvas shape (16:9, 9:16, 1:1, 4:5)", "", Box::new(CycleAspect)),
        ("Show / hide media", "⌘1", Box::new(ToggleMedia)),
        ("Show / hide inspector", "⌘2", Box::new(ToggleInspector)),
        ("Add text at the playhead", "T  ⌘T", Box::new(AddText)),
        ("Choose font (selected title)", "", Box::new(ChooseFont)),
        (
            "Make a symbol from the selection (reuse it anywhere)",
            "⌥⌘K",
            Box::new(MakeSymbol),
        ),
        ("Break a symbol apart into its clips", "⌥⌘B", Box::new(BreakApart)),
        (
            "Add a transition (dissolve) at the cut nearest the playhead",
            "⇧⌘T",
            Box::new(AddTransition),
        ),
        (
            "Freeze frame: hold the frame at the playhead",
            "⌥F",
            Box::new(FreezeFrame),
        ),
        ("Play the selection backwards", "", Box::new(ReverseClip)),
        ("Keyframe place and size at the playhead", "⌥K", Box::new(AddKeyframe)),
        (
            "Add captions from what is said (selected clip)",
            "",
            Box::new(AddCaptions),
        ),
        ("Show symbols", "", Box::new(ShowSymbols)),
        ("Story view / edit view", "⌘3", Box::new(ToggleStory)),
        ("Add a story beat", "B", Box::new(AddBeat)),
        ("Mark a cue at the playhead", "C", Box::new(AddCue)),
        ("Copy the shot list", "", Box::new(CopyShotList)),
        ("Load a script for the teleprompter", "", Box::new(LoadScript)),
        (
            "Cut the selected take to the script (hears what was read)",
            "",
            Box::new(CutToScript),
        ),
        ("Record the screen", "⇧⌘R", Box::new(RecordScreen)),
        ("Show media", "", Box::new(ShowMedia)),
        ("Show text styles", "", Box::new(ShowTextStyles)),
        ("Show colours", "", Box::new(ShowColours)),
        ("Reset layout", "", Box::new(ResetLayout)),
        ("Command menu", "⌘/", Box::new(CommandMenu)),
        ("Minimize window", "⌘M", Box::new(Minimize)),
        ("Zoom window", "", Box::new(ZoomWindow)),
        ("Full screen", "⌃⌘F", Box::new(ToggleFullScreen)),
        ("Quit", "⌘Q", Box::new(Quit)),
    ]
}
