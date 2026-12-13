use std::path::Path;

use exthost::scan::scan_extension;
use gpui::{Entity, Keystroke, TestAppContext, VisualTestContext, point, px};
use serde_json::json;

use super::{PRESET_COLORS, PRESET_ICONS, Row, with_terminal_appearance_actions};
use crate::host_sync::HostSync;
use crate::languages::Languages;
use crate::menus::MenuAction;
use crate::theme::load_theme;
use crate::workbench::Workbench;
use crate::workbench::icon_select_box::IconTarget;

fn command(id: &str) -> MenuAction {
    MenuAction::Command { id: id.into(), title: id.into(), enabled: true, checked: false, alt: None }
}

fn ids(actions: &[MenuAction]) -> Vec<&str> {
    actions
        .iter()
        .map(|action| match action {
            MenuAction::Command { id, .. } if id == "appearanceCustomization.appearance" => "appearance",
            MenuAction::Command { id, .. } => id.as_str(),
            MenuAction::Separator => "---",
            MenuAction::Submenu { title, .. } => title.as_str(),
        })
        .collect()
}

/// terminalActions.test.ts "the appearance items replace the Change Color... and Change Icon... items in place", the
/// combined layout.
#[test]
fn the_appearance_item_replaces_the_change_color_and_change_icon_items_in_place() {
    let tab = with_terminal_appearance_actions(vec![command("workbench.action.terminal.changeColorActiveTab"), command("workbench.action.terminal.changeIconActiveTab"), command("workbench.action.terminal.renameActiveTab")]);
    assert_eq!(ids(&tab), ["appearance", "workbench.action.terminal.renameActiveTab"]);
    let editor = with_terminal_appearance_actions(vec![command("contributed"), MenuAction::Separator, command("workbench.action.terminal.changeColor"), command("workbench.action.terminal.changeIcon"), command("workbench.action.terminal.rename")]);
    assert_eq!(ids(&editor), ["contributed", "---", "appearance", "workbench.action.terminal.rename"]);
}

/// terminalActions.test.ts "offers the shared bright presets": appearanceValue.ts `APPEARANCE_PRESET_COLORS`.
#[test]
fn terminals_offer_the_shared_bright_presets() {
    let palette: Vec<String> = PRESET_COLORS.iter().map(|(id, label)| format!("{id} {label}")).collect();
    assert_eq!(
        palette,
        [
            "terminal.ansiBrightRed Red",
            "terminal.ansiBrightYellow Yellow",
            "terminal.ansiBrightGreen Green",
            "terminal.ansiBrightCyan Cyan",
            "terminal.ansiBrightBlue Blue",
            "terminal.ansiBrightMagenta Magenta",
            "terminal.ansiBrightBlack Gray",
            "terminal.ansiBrightWhite White",
        ]
    );
    assert_eq!(PRESET_ICONS, ["github-alt", "lightbulb", "bell", "beaker", "book", "symbol-method", "heart", "globe"]);
}

fn workbench<'a>(cx: &'a mut TestAppContext, name: &str) -> (Entity<Workbench>, &'a mut VisualTestContext) {
    let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
    let theme = load_theme(&[scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap()], "Dark Modern").unwrap();
    let dir = std::env::temp_dir().join(format!("code-gpui-appearance-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let settings = std::sync::Arc::new(std::sync::Mutex::new(config::service::Settings::load(config::registry::Registry::with_extensions(&[]), dir.join("User"), None)));
    let (workbench, cx) = cx.add_window_view(|_, cx| Workbench::new(theme, app_root.clone(), None, Languages::new(&[]), settings, HostSync::new(std::sync::mpsc::channel().0), cx));
    workbench.update_in(cx, |workbench, window, _| {
        workbench.auxiliary_windows.main_window = Some(window.window_handle());
        workbench.update_setting("workbench.appearanceCustomization.enabled", json!(true));
    });
    (workbench, cx)
}

fn key(workbench: &mut Workbench, key: &'static str, window: &mut gpui::Window, cx: &mut gpui::Context<Workbench>) {
    assert!(workbench.context_menu_key(&Keystroke::parse(key).unwrap(), window, cx), "the menu takes {key}");
}

fn menu_ids(workbench: &Workbench, level: usize) -> Vec<String> {
    ids(&workbench.context_menu.as_ref().expect("a context menu is open").levels[level].actions).into_iter().map(str::to_owned).collect()
}

/// appearanceCustomization.test.ts "the menu has one Appearance item, whose flyout offers a color row and an icon row
/// that apply choices, stay open", and "Reset to Default in each row clears only its property and is checked while
/// that property is the default", for a terminal tab.
#[gpui::test]
fn the_tab_menu_has_one_appearance_item_whose_flyout_applies_choices_and_stays_open(cx: &mut TestAppContext) {
    let (workbench, cx) = workbench(cx, "flyout");
    workbench.update_in(cx, |workbench, window, cx| {
        workbench.create_terminal(None, false, window, cx);
        let id = workbench.terminal_view.active_instance_id().expect("a terminal");
        workbench.terminal_tab_right_click(id, point(px(400.), px(300.)), window, cx);
        let items = menu_ids(workbench, 0);
        let appearance = items.iter().position(|item| item == "appearance").expect("the Appearance item");
        assert_eq!(items[appearance + 1], "workbench.action.terminal.renameActiveTab");
        assert!(!items.iter().any(|item| item.contains("changeColor") || item.contains("changeIcon")));

        // Right on the item opens its flyout with Reset Color to Default focused, the color being the default.
        workbench.context_menu.as_mut().unwrap().levels[0].focused = Some(appearance);
        key(workbench, "right", window, cx);
        assert!(workbench.context_menu.as_ref().unwrap().levels[1].content);
        assert_eq!(workbench.appearance.as_ref().unwrap().focused, Some((Row::Color, 8)));

        // A swatch applies its color and keeps the menu and the flyout open; Down keeps the column in the Icon row.
        key(workbench, "home", window, cx);
        key(workbench, "right", window, cx);
        key(workbench, "enter", window, cx);
        assert_eq!(workbench.terminal_view.instance(id).unwrap().launch.color.as_deref(), Some("terminal.ansiBrightYellow"));
        assert_eq!(workbench.context_menu.as_ref().unwrap().levels.len(), 2);
        key(workbench, "down", window, cx);
        key(workbench, "space", window, cx);
        assert_eq!(workbench.terminal_view.instance(id).unwrap().icon(), "lightbulb");
        assert!(workbench.appearance_checked(id, Row::Icon, 1) && !workbench.appearance_checked(id, Row::Icon, 8));

        // Reset Icon to Default clears only the icon, and is checked then.
        key(workbench, "end", window, cx);
        key(workbench, "left", window, cx);
        key(workbench, "enter", window, cx);
        let instance = workbench.terminal_view.instance(id).unwrap();
        assert_eq!((instance.icon(), instance.launch.color.as_deref()), ("terminal", Some("terminal.ansiBrightYellow")));
        assert!(workbench.appearance_checked(id, Row::Icon, 8));

        // Left on a row's first choice closes the flyout back to its item, the menu open; Escape then closes the menu.
        key(workbench, "home", window, cx);
        key(workbench, "left", window, cx);
        assert_eq!(workbench.context_menu.as_ref().unwrap().levels.len(), 1);
        assert_eq!(workbench.context_menu.as_ref().unwrap().levels[0].focused, Some(appearance));
        key(workbench, "escape", window, cx);
        assert!(workbench.context_menu.is_none() && workbench.appearance.is_none());
    });
}

/// appearanceCustomization.test.ts "More expands one section at a time below the rows, a click on More Icons focuses
/// its search, and Up and Down move between the rows and into the section" and "terminals offer the color presets and
/// Reset without More Colors, and More Icons searches Codicons only".
#[gpui::test]
fn more_icons_expands_the_icon_search_below_the_rows(cx: &mut TestAppContext) {
    let (workbench, cx) = workbench(cx, "more");
    workbench.update_in(cx, |workbench, window, cx| {
        workbench.create_terminal(None, false, window, cx);
        let id = workbench.terminal_view.active_instance_id().expect("a terminal");
        workbench.terminal_tab_right_click(id, point(px(400.), px(300.)), window, cx);
        let appearance = menu_ids(workbench, 0).iter().position(|item| item == "appearance").unwrap();
        workbench.context_menu.as_mut().unwrap().levels[0].focused = Some(appearance);
        key(workbench, "enter", window, cx);
        assert_eq!(Row::Color.len(), 9, "eight swatches and Reset, no More Colors");

        // From the keyboard, More Icons toggles its section and keeps the focus.
        key(workbench, "down", window, cx);
        key(workbench, "end", window, cx);
        key(workbench, "enter", window, cx);
        let session = workbench.appearance.as_ref().unwrap();
        assert!(session.expanded);
        assert_eq!(session.focused, Some((Row::Icon, 9)));
        assert!(matches!(workbench.icon_select.picker.as_ref().map(|picker| &picker.target), Some(IconTarget::Appearance(target)) if *target == id));

        // Down from the Icon row reaches the search, whose grid picks an icon without closing anything.
        key(workbench, "down", window, cx);
        assert_eq!(workbench.appearance.as_ref().unwrap().focused, None, "the search has the focus, no choice");
        workbench.select_icon(Some("rocket"), window, cx);
        assert_eq!(workbench.terminal_view.instance(id).unwrap().icon(), "rocket");
        assert!(workbench.icon_select.picker.is_some());
        assert_eq!(workbench.context_menu.as_ref().unwrap().levels.len(), 2);

        // Activating More Icons again collapses the section.
        workbench.focus_appearance_row(Row::Icon, Some(9));
        workbench.activate_appearance_choice(Row::Icon, 9, false, window, cx);
        assert!(!workbench.appearance.as_ref().unwrap().expanded);
        assert!(workbench.icon_select.picker.is_none());
    });
}

/// appearanceCustomization.test.ts "... a click on More Icons focuses its search": the menu stays open with the focus in
/// its flyout's search.
#[gpui::test]
fn a_click_on_more_icons_focuses_the_search_with_the_menu_open(cx: &mut TestAppContext) {
    let (workbench, cx) = workbench(cx, "click");
    cx.update(|window, _| window.activate_window());
    workbench.update_in(cx, |workbench, window, cx| {
        workbench.create_terminal(None, false, window, cx);
        let id = workbench.terminal_view.active_instance_id().expect("a terminal");
        workbench.terminal_tab_right_click(id, point(px(400.), px(300.)), window, cx);
        let appearance = menu_ids(workbench, 0).iter().position(|item| item == "appearance").unwrap();
        workbench.context_menu.as_mut().unwrap().levels[0].focused = Some(appearance);
        key(workbench, "enter", window, cx);
        assert!(workbench.context_menu.as_ref().unwrap().focus.is_focused(window), "the menu has the focus");
    });
    cx.run_until_parked();
    let more = cx.debug_bounds("appearance-icon-9").expect("More Icons shows");
    cx.simulate_click(more.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    workbench.update_in(cx, |workbench, window, _| {
        assert!(workbench.context_menu.is_some(), "the menu stays open");
        assert!(workbench.appearance.as_ref().unwrap().expanded);
        assert!(workbench.appearance_search_focused(window), "the search has the focus");
    });
}

/// terminalActions.test.ts "aliases open the requested row" and "without the appearance items, the commands open the
/// Change Icon... and Change Color... quick picks".
#[gpui::test]
fn the_change_color_and_change_icon_commands_open_the_panel_on_its_own(cx: &mut TestAppContext) {
    let (workbench, cx) = workbench(cx, "commands");
    workbench.update_in(cx, |workbench, window, cx| {
        workbench.create_terminal(None, false, window, cx);
        // A Linux default profile names its own icon (CI linux arm64), which leaves Reset to Default unchecked.
        workbench.terminal_view.active_instance_mut().unwrap().launch.icon = None;
        workbench.execute_command("workbench.action.terminal.changeIconActiveTab", Vec::new(), window, cx);
        let menu = workbench.context_menu.as_ref().expect("the panel shows on its own");
        assert!(menu.levels.len() == 1 && menu.levels[0].content);
        assert_eq!(workbench.appearance.as_ref().unwrap().focused, Some((Row::Icon, 8)));
        // Escape on the panel on its own closes it.
        key(workbench, "escape", window, cx);
        assert!(workbench.context_menu.is_none());
        workbench.execute_command("workbench.action.terminal.changeColor", Vec::new(), window, cx);
        assert_eq!(workbench.appearance.as_ref().unwrap().focused, Some((Row::Color, 8)));
        workbench.hide_context_menu(window, cx);

        workbench.update_setting("workbench.appearanceCustomization.enabled", json!(false));
        workbench.execute_command("workbench.action.terminal.changeIcon", Vec::new(), window, cx);
        assert!(workbench.context_menu.is_none());
        assert!(matches!(workbench.icon_select.picker.as_ref().map(|picker| &picker.target), Some(IconTarget::Terminal(_))));
    });
}

/// terminalActions.test.ts "an editor tab context menu shows the rows for its clicked terminal".
#[gpui::test]
fn a_terminal_editor_tab_menu_has_the_appearance_item(cx: &mut TestAppContext) {
    let (workbench, cx) = workbench(cx, "editor");
    workbench.update_in(cx, |workbench, window, cx| {
        workbench.execute_command("workbench.action.createTerminalEditorSameGroup", Vec::new(), window, cx);
        let id = workbench.active_terminal_editor().unwrap();
        let index = workbench.editors.active_index().expect("the terminal editor");
        workbench.show_tab_context_menu(index, gpui::Bounds { origin: point(px(100.), px(40.)), size: gpui::Size::default() }, window, cx);
        let items = menu_ids(workbench, 0);
        let appearance = items.iter().position(|item| item == "appearance").expect("the Appearance item");
        assert_eq!(items[appearance + 1], "workbench.action.terminal.moveToTerminalPanel");
        assert_eq!(workbench.appearance.as_ref().unwrap().terminal, id);
    });
}
