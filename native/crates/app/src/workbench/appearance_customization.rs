//! workbench/browser/appearanceCustomization (1.150.0, #351947), the terminal part: with
//! `workbench.appearanceCustomization.enabled`, the terminal tab menus show one Appearance item in place of Change
//! Color... and Change Icon... (terminalContextMenu.ts `withTerminalAppearanceActions`), and the Change Color and Change
//! Icon commands open the same panel on its own. The panel (appearanceCustomizationWidget.ts `AppearanceCombinedPanel`)
//! has a Color row and an Icon row whose choices apply at once and keep the menu open; More Icons expands the icon
//! search below them.

use gpui::{AnyElement, BoxShadow, Context, Keystroke, Rgba, Window, div, point, prelude::*, px, rgba};

use super::Workbench;
use super::context_menu::ContextMenu;
use super::icon_select_box::{Grid, IconSelectBox, IconTarget, grid};
use crate::menus::MenuAction;

#[cfg(test)]
mod tests;

/// appearanceCustomization.ts `appearanceActionId`: the Appearance item, a `MenuContentAction` that the context menu
/// shows as a submenu item whose flyout is the panel.
const ITEM_ID: &str = "appearanceCustomization.appearance";

pub(super) fn item() -> MenuAction {
    MenuAction::Command { id: ITEM_ID.into(), title: "Appearance".into(), enabled: true, checked: false, alt: None }
}

pub(super) fn is_item(action: &MenuAction) -> bool {
    matches!(action, MenuAction::Command { id, .. } if id == ITEM_ID)
}

/// appearanceValue.ts `APPEARANCE_PRESET_COLORS`: the bright ANSI colors, by theme color id and name.
pub const PRESET_COLORS: [(&str, &str); 8] = [
    ("terminal.ansiBrightRed", "Red"),
    ("terminal.ansiBrightYellow", "Yellow"),
    ("terminal.ansiBrightGreen", "Green"),
    ("terminal.ansiBrightCyan", "Cyan"),
    ("terminal.ansiBrightBlue", "Blue"),
    ("terminal.ansiBrightMagenta", "Magenta"),
    ("terminal.ansiBrightBlack", "Gray"),
    ("terminal.ansiBrightWhite", "White"),
];

/// appearanceCustomizationWidget.ts `presetIcons`.
pub const PRESET_ICONS: [&str; 8] = ["github-alt", "lightbulb", "bell", "beaker", "book", "symbol-method", "heart", "globe"];

/// terminalContextMenu.ts `appearanceCommandIds`.
const APPEARANCE_COMMANDS: [&str; 4] = [
    "workbench.action.terminal.changeColorActiveTab",
    "workbench.action.terminal.changeColor",
    "workbench.action.terminal.changeIconActiveTab",
    "workbench.action.terminal.changeIcon",
];

/// `iconSize` and `iconGap`: a choice's square target and the space between choices.
const CHOICE: f32 = 32.;
const GAP: f32 = 2.;
/// `--vscode-spacing-size40`: the panel's padding around its rows.
const PADDING: f32 = 4.;
/// `.appearance-combined-panel`: ten choices wide, the presets, Reset to Default and More of each row, with the gaps,
/// the padding and the 1px border.
pub(super) const PANEL_WIDTH: f32 = 348.;
/// The border, the padding, the two rows and the 2px under the Color row.
pub(super) const COLLAPSED_HEIGHT: f32 = 2. + 2. * PADDING + 2. * CHOICE + GAP;
/// The expanded section's divider: 2px above and below a 1px line.
const DIVIDER_HEIGHT: f32 = 2. * GAP + 1.;
/// `iconGridHeight`: six rows of the icon grid.
const ICON_GRID_HEIGHT: f32 = (CHOICE + GAP) * 6.;
/// The icon section without its grid: IconSelectBox's 10px margins, moved up 6px (`margin-top:
/// calc(var(--vscode-spacing-size40) - 10px)`), and its search with the 10px under it.
const ICON_SECTION_CHROME: f32 = PADDING + 35. + 10.;
/// cornerRadius.medium and cornerRadius.small under Modern UI.
const RADIUS: f32 = 6.;
const CHOICE_RADIUS: f32 = 4.;
const SWATCH: f32 = 14.;

/// A row of the panel: Color has the eight swatches and Reset Color to Default; Icon the eight preset icons, Reset Icon
/// to Default and More Icons.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Row {
    Color,
    Icon,
}

impl Row {
    fn len(self) -> usize {
        match self {
            Row::Color => PRESET_COLORS.len() + 1,
            Row::Icon => PRESET_ICONS.len() + 2,
        }
    }
}

const RESET: usize = 8;
const MORE: usize = 9;

/// The open Appearance item or panel: the terminal it changes, the choice with the keyboard focus, and whether More
/// Icons shows the icon search.
#[derive(Debug, PartialEq)]
pub struct Appearance {
    pub terminal: u32,
    pub focused: Option<(Row, usize)>,
    pub expanded: bool,
}

/// terminalContextMenu.ts `withTerminalAppearanceActions`: the Appearance item in place of the first Change Color... or
/// Change Icon... item, the others dropped.
pub fn with_terminal_appearance_actions(actions: Vec<MenuAction>) -> Vec<MenuAction> {
    let mut replaced = false;
    let mut result = Vec::with_capacity(actions.len());
    for action in actions {
        let is_appearance_command = matches!(&action, MenuAction::Command { id, .. } if APPEARANCE_COMMANDS.contains(&id.as_str()));
        if !is_appearance_command {
            result.push(action);
        } else if !replaced {
            replaced = true;
            result.push(item());
        }
    }
    result
}

/// The icon search's grid: `layoutIconSearch` lays the select box out as wide as the panel plus its 15px insets less
/// the 4px padding on each side, with 32px icons 2px apart.
pub(super) fn icon_grid() -> Grid {
    grid(PANEL_WIDTH - 2. + 2. * (15. - PADDING), CHOICE, GAP)
}

/// The panel's height: the expanded icon search shows up to six rows of icons, fewer where the window is short
/// (`layoutIconSearch`).
pub(super) fn panel_height(expanded: bool, viewport_height: f32) -> f32 {
    match expanded {
        false => COLLAPSED_HEIGHT,
        true => COLLAPSED_HEIGHT + DIVIDER_HEIGHT + ICON_SECTION_CHROME + icon_grid_height(viewport_height),
    }
}

fn icon_grid_height(viewport_height: f32) -> f32 {
    let others = COLLAPSED_HEIGHT + DIVIDER_HEIGHT + ICON_SECTION_CHROME;
    (viewport_height - others).min(ICON_GRID_HEIGHT).max(36.)
}

/// `.appearance-choice[aria-checked='true']::after`: an 8 by 3 marker flush with the target's bottom edge.
pub(super) fn current_marker(color: Rgba) -> impl IntoElement {
    div().absolute().bottom_0().left(px(CHOICE / 2. - 4.)).w(px(8.)).h(px(3.)).rounded_full().bg(color)
}

impl Workbench {
    /// appearanceCustomization.ts `enabled`, read as a menu or command opens.
    pub(super) fn appearance_customization_enabled(&self) -> bool {
        self.setting("workbench.appearanceCustomization.enabled") == true
    }

    /// terminalActions.ts `getTerminalAppearanceOptions`' `appearance`: the terminal's icon unless it is
    /// `terminal.integrated.tabs.defaultIcon`, and its color.
    pub(super) fn terminal_appearance(&self, id: u32) -> (Option<String>, Option<String>) {
        let Some(instance) = self.terminal_view.instance(id) else { return (None, None) };
        let default_icon = self.setting("terminal.integrated.tabs.defaultIcon");
        let icon = Some(instance.icon()).filter(|icon| default_icon.as_str().unwrap_or("terminal") != *icon).map(str::to_owned);
        (icon, instance.launch.color.clone().filter(|color| !color.is_empty()))
    }

    /// getTerminalAppearanceOptions' `apply` and `resetProperty`: `None` resets the property, the icon to the default
    /// one (`changeIcon(null)` drops the launch config's), the color to none.
    pub(super) fn apply_terminal_appearance(&mut self, id: u32, row: Row, value: Option<&str>, cx: &mut Context<Self>) {
        let Some(instance) = self.terminal_view.instance_mut(id) else { return };
        match row {
            Row::Color => instance.launch.color = value.map(str::to_owned),
            Row::Icon => {
                instance.user_icon = value.map(str::to_owned);
                if value.is_none() {
                    instance.launch.icon = None;
                }
            }
        }
        cx.notify();
    }

    /// terminalTabbedView.ts and terminalActions.ts `TerminalEditorTabContextMenuAdapter`: a tab menu of `terminal`
    /// with the Appearance item, its actions to show.
    pub(super) fn open_terminal_appearance_menu(&mut self, terminal: u32, actions: Vec<MenuAction>) -> Vec<MenuAction> {
        self.appearance = Some(Appearance { terminal, focused: None, expanded: false });
        with_terminal_appearance_actions(actions)
    }

    /// terminalActions.ts `TerminalAppearanceCustomization.show`: the panel on its own for the Change Color and Change
    /// Icon commands, focused on the row of `initial`.
    pub(super) fn show_terminal_appearance(&mut self, terminal: u32, initial: Row, window: &mut Window, cx: &mut Context<Self>) {
        let anchor = self.terminal_view.pane_bounds.get(&terminal).map_or_else(|| gpui::Bounds::new(point(px(0.), px(0.)), window.viewport_size()).center(), |bounds| bounds.origin);
        self.appearance = Some(Appearance { terminal, focused: None, expanded: false });
        self.show_appearance_context_view(gpui::Bounds { origin: anchor, size: gpui::Size::default() }, window, cx);
        if let Some(menu) = self.context_menu.as_mut() {
            menu.keyboard_navigation = true;
        }
        self.focus_appearance_start();
        if initial == Row::Icon {
            self.focus_appearance_row(Row::Icon, None);
        }
    }

    /// `renderPanel`: the flyout opens collapsed; from the keyboard or a click with its first choice focused.
    pub(super) fn open_appearance_flyout(&mut self, select_first: bool) {
        self.close_appearance_search();
        let Some(appearance) = self.appearance.as_mut() else { return };
        appearance.expanded = false;
        appearance.focused = None;
        if select_first {
            self.focus_appearance_start();
        }
    }

    /// `AppearanceCombinedPanel.focus`: the checked choice of the Color row, Reset Color to Default at the default.
    pub(super) fn focus_appearance_start(&mut self) {
        self.focus_appearance_row(Row::Color, None);
    }

    /// `AppearancePresetRow.focus`, or `focusPreset` at `column`: the row's tab stop is the choice at `column`, else
    /// the checked one.
    fn focus_appearance_row(&mut self, row: Row, column: Option<usize>) {
        let Some(appearance) = self.appearance.as_ref() else { return };
        let index = column.map(|column| column.min(row.len() - 1)).unwrap_or_else(|| (0..row.len()).find(|index| self.appearance_checked(appearance.terminal, row, *index)).unwrap_or(0));
        self.appearance.as_mut().expect("checked above").focused = Some((row, index));
    }

    /// Whether choice `index` of `row` is the terminal's: its color or icon, or Reset to Default at the default.
    fn appearance_checked(&self, terminal: u32, row: Row, index: usize) -> bool {
        let (icon, color) = self.terminal_appearance(terminal);
        match row {
            Row::Color if index == RESET => color.is_none(),
            Row::Color => color.as_deref() == Some(PRESET_COLORS[index].0),
            Row::Icon if index == RESET => icon.is_none(),
            Row::Icon if index == MORE => false,
            Row::Icon => icon.as_deref() == Some(PRESET_ICONS[index]),
        }
    }

    /// The menu hides: the panel and its icon search go with it.
    pub(super) fn close_appearance(&mut self) {
        self.close_appearance_search();
        self.appearance = None;
    }

    fn close_appearance_search(&mut self) {
        if self.icon_select.picker.as_ref().is_some_and(|picker| matches!(picker.target, IconTarget::Appearance(_))) {
            self.icon_select.picker = None;
        }
    }

    /// A choice applies at once and keeps the menu open; More Icons shows or hides the icon search, which a click also
    /// focuses so typing goes there (`createMore`).
    fn activate_appearance_choice(&mut self, row: Row, index: usize, pointer: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(appearance) = self.appearance.as_mut() else { return };
        let terminal = appearance.terminal;
        appearance.focused = Some((row, index));
        match (row, index) {
            (Row::Color, RESET) | (Row::Icon, RESET) => self.apply_terminal_appearance(terminal, row, None, cx),
            (Row::Color, index) => self.apply_terminal_appearance(terminal, row, Some(PRESET_COLORS[index].0), cx),
            (Row::Icon, MORE) => self.toggle_appearance_icons(pointer, window, cx),
            (Row::Icon, index) => self.apply_terminal_appearance(terminal, row, Some(PRESET_ICONS[index]), cx),
        }
        if let Some(menu) = self.context_menu.as_mut().filter(|_| pointer) {
            menu.keyboard_navigation = false;
        }
        cx.notify();
    }

    /// `toggle`: the panel grows or shrinks and stays where it opened, moving only as far as it must to stay in the
    /// window (menu.ts `keepMenuContentInWindow`).
    fn toggle_appearance_icons(&mut self, focus_search: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(appearance) = self.appearance.as_mut() else { return };
        appearance.expanded = !appearance.expanded;
        let (terminal, expanded) = (appearance.terminal, appearance.expanded);
        match expanded {
            true => {
                self.icon_select.picker = Some(IconSelectBox::new(IconTarget::Appearance(terminal)));
                self.icon_select.search_focus.get_or_insert_with(|| cx.focus_handle());
                self.icon_select.grid_focus.get_or_insert_with(|| cx.focus_handle());
            }
            false => self.close_appearance_search(),
        }
        let viewport = window.viewport_size();
        let height = panel_height(expanded, f32::from(viewport.height));
        if let Some(level) = self.context_menu.as_mut().and_then(|menu| menu.levels.iter_mut().find(|level| level.content)) {
            level.origin.y = level.origin.y.min(viewport.height - px(height)).max(px(0.));
        }
        if expanded && focus_search {
            self.focus_appearance_search(window, cx);
        }
    }

    fn focus_appearance_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(focus) = self.icon_select.search_focus.clone() else { return };
        if let Some(picker) = self.icon_select.picker.as_mut() {
            picker.grid_focused = false;
        }
        if let Some(appearance) = self.appearance.as_mut() {
            appearance.focused = None;
        }
        window.focus(&focus, cx);
        self.blink_caret(super::input_box_view::InputId::IconSelectSearch, window, cx);
    }

    fn appearance_search_focused(&self, window: &Window) -> bool {
        let icon_select = &self.icon_select;
        icon_select.picker.as_ref().is_some_and(|picker| matches!(picker.target, IconTarget::Appearance(_)))
            && [&icon_select.search_focus, &icon_select.grid_focus].into_iter().flatten().any(|focus| focus.is_focused(window))
    }

    /// The panel's keys (`AppearancePresetRow.onKeyDown`, `AppearancePanel.onKeyDown`): Left and Right within a row,
    /// Up and Down between the rows keeping the column and Down into the icon search, Enter and Space apply, Tab moves
    /// between the rows, and Escape or Left on a row's first choice closes the flyout back to its item. The icon search
    /// keeps its own keys but Up from the search and Escape.
    pub(super) fn appearance_key(&mut self, keystroke: &Keystroke, level: usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(appearance) = self.appearance.as_ref() else { return false };
        let key = keystroke.key.as_str();
        if self.appearance_search_focused(window) {
            let search_input = self.icon_select.picker.as_ref().is_some_and(|picker| !picker.grid_focused);
            match key {
                "escape" if !keystroke.modifiers.modified() => self.leave_appearance(level, window, cx),
                "up" if !keystroke.modifiers.modified() && search_input => {
                    self.focus_appearance_row(Row::Icon, None);
                    self.focus_appearance_menu(window, cx);
                }
                _ => return false,
            }
            cx.notify();
            return true;
        }
        let shift_tab = key == "tab" && keystroke.modifiers == gpui::Modifiers::shift();
        if keystroke.modifiers.modified() && !shift_tab {
            return false;
        }
        let expanded = appearance.expanded;
        let Some((row, index)) = appearance.focused else {
            // The panel opened by hover has no choice focused yet; the first key focuses the start.
            match key {
                "escape" | "left" => self.leave_appearance(level, window, cx),
                _ => self.focus_appearance_start(),
            }
            cx.notify();
            return true;
        };
        match key {
            "escape" => self.leave_appearance(level, window, cx),
            "left" if index == 0 => self.leave_appearance(level, window, cx),
            "left" => self.focus_appearance_row(row, Some(index - 1)),
            "right" => self.focus_appearance_row(row, Some(index + 1)),
            "home" => self.focus_appearance_row(row, Some(0)),
            "end" => self.focus_appearance_row(row, Some(row.len() - 1)),
            "up" if row == Row::Icon => self.focus_appearance_row(Row::Color, Some(index)),
            "down" if row == Row::Color => self.focus_appearance_row(Row::Icon, Some(index)),
            "down" if expanded => self.focus_appearance_search(window, cx),
            "tab" if shift_tab && row == Row::Color && expanded => self.focus_appearance_search(window, cx),
            "tab" if shift_tab && row == Row::Color => self.focus_appearance_row(Row::Icon, None),
            "tab" if shift_tab => self.focus_appearance_row(Row::Color, None),
            "tab" if row == Row::Icon && expanded => self.focus_appearance_search(window, cx),
            "tab" if row == Row::Icon => self.focus_appearance_row(Row::Color, None),
            "tab" => self.focus_appearance_row(Row::Icon, None),
            "enter" | "space" => self.activate_appearance_choice(row, index, false, window, cx),
            _ => {}
        }
        cx.notify();
        true
    }

    /// `leave`: a flyout closes back to its item with the menu open; the panel on its own closes.
    fn leave_appearance(&mut self, level: usize, window: &mut Window, cx: &mut Context<Self>) {
        if level == 0 {
            return self.hide_context_menu(window, cx);
        }
        self.close_appearance_search();
        if let Some(appearance) = self.appearance.as_mut() {
            appearance.focused = None;
            appearance.expanded = false;
        }
        self.focus_appearance_menu(window, cx);
        if let Some(menu) = self.context_menu.as_mut() {
            menu.levels.truncate(level);
            menu.submenu_timer = None;
        }
    }

    /// The keys come back to the menu from the icon search.
    fn focus_appearance_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(focus) = self.context_menu.as_ref().map(|menu| menu.focus.clone()) {
            window.focus(&focus, cx);
        }
    }

    /// The pointer in the flyout keeps it and its item open, as the content is inside the item's element.
    fn appearance_panel_hover(&mut self, level: usize, cx: &mut Context<Self>) {
        let Some(menu) = self.context_menu.as_mut() else { return };
        let Some(parent) = menu.levels.get(level).and_then(|open| open.parent) else { return };
        if menu.submenu_timer.is_some() || menu.levels[level - 1].focused != Some(parent) {
            menu.submenu_timer = None;
            menu.levels[level - 1].focused = Some(parent);
            cx.notify();
        }
    }

    /// `AppearanceCombinedPanel` at level `level` of the menu: the rows, then below a divider the icon search while More
    /// Icons is expanded.
    pub(super) fn appearance_panel(&self, menu: &ContextMenu, level: usize, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(appearance) = self.appearance.as_ref() else { return div().into_any_element() };
        let open = &menu.levels[level];
        let high_contrast = self.theme.kind.is_high_contrast();
        let border = self.theme.color("menu.border").or(self.theme.color("contrastBorder").filter(|_| high_contrast));
        let keyboard_focus = menu.keyboard_navigation;
        let color_row: Vec<_> = (0..Row::Color.len()).map(|index| self.appearance_choice(appearance, Row::Color, index, keyboard_focus, cx)).collect();
        let icon_row: Vec<_> = (0..Row::Icon.len()).map(|index| self.appearance_choice(appearance, Row::Icon, index, keyboard_focus, cx)).collect();
        let row = || div().flex().items_center().gap(px(GAP)).mx(px(PADDING));
        let section = appearance.expanded.then(|| {
            let picker = self.icon_select.picker.as_ref().filter(|picker| matches!(picker.target, IconTarget::Appearance(_)));
            let divider = div().my(px(GAP)).h(px(1.)).bg(self.color("menu.separatorBackground"));
            let icons = picker.map(|picker| {
                let viewport_height = f32::from(window.viewport_size().height);
                // IconSelectBox's `margin: 10px 15px`, pulled 6px up and 11px out to the panel's padding.
                div().mt(px(PADDING)).mb(px(10.)).mx(px(PADDING)).flex().flex_col().child(self.icon_select_search(window, cx)).child(self.icon_grid(picker, icon_grid(), icon_grid_height(viewport_height), window, cx))
            });
            // A flex column: block layout would collapse the divider's bottom margin into the search's top one.
            div().flex().flex_col().child(divider).children(icons)
        });
        let panel = div()
            .id(("appearance-panel", level))
            .debug_selector(|| "appearance-panel".into())
            .absolute()
            .left(open.origin.x)
            .top(open.origin.y)
            .w(px(PANEL_WIDTH))
            .py(px(PADDING))
            .rounded(px(RADIUS))
            .border_1()
            .border_color(border.unwrap_or_default())
            .text_color(self.foreground_or("menu.foreground"))
            .occlude()
            .when(high_contrast, |panel| panel.bg(self.color("menu.background")))
            .when(!high_contrast, |panel| {
                // --vscode-shadow-lg, as the menu's.
                panel.child(self.frosted_glass("menu.background", RADIUS)).shadow(vec![BoxShadow { color: rgba(0x00000024).into(), offset: point(px(0.), px(0.)), blur_radius: px(6.), spread_radius: px(0.), inset: false }])
            })
            .on_mouse_move(cx.listener(move |workbench, _: &gpui::MouseMoveEvent, _, cx| workbench.appearance_panel_hover(level, cx)))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(row().mb(px(GAP)).children(color_row))
            .child(row().children(icon_row))
            .children(section);
        panel.into_any_element()
    }

    /// One 32px choice: a swatch, a preset icon, Reset to Default (`circle-slash`) or More Icons (`ellipsis`), the
    /// checked one with its marker, the focused one filled and outlined while the keyboard moves.
    fn appearance_choice(&self, appearance: &Appearance, row: Row, index: usize, keyboard_focus: bool, cx: &mut Context<Self>) -> AnyElement {
        let foreground = self.foreground_or("menu.foreground");
        let content = match (row, index) {
            (_, RESET) => self.icon("circle-slash", CHOICE, 16., foreground),
            (Row::Icon, MORE) => self.icon("ellipsis", CHOICE, 16., foreground),
            (Row::Icon, index) => self.icon(PRESET_ICONS[index], CHOICE, 16., foreground),
            (Row::Color, index) => {
                let ink = self.theme.color("menu.border").unwrap_or(self.color("descriptionForeground"));
                let swatch = div().size(px(SWATCH)).rounded_full().border_1().border_color(ink).bg(self.color(PRESET_COLORS[index].0));
                div().size(px(CHOICE)).flex().items_center().justify_center().child(swatch)
            }
        };
        let checked = self.appearance_checked(appearance.terminal, row, index);
        let focused = keyboard_focus && appearance.focused == Some((row, index));
        let hover = self.color("toolbar.hoverBackground");
        let focus_border = self.color("focusBorder");
        content
            .id((if row == Row::Color { "appearance-color" } else { "appearance-icon" }, index))
            .debug_selector(move || format!("appearance-{}-{index}", if row == Row::Color { "color" } else { "icon" }))
            .relative()
            .flex_none()
            .rounded(px(CHOICE_RADIUS))
            .cursor_pointer()
            .hover(|choice| choice.bg(hover))
            .when(focused, |choice| {
                // `:focus-visible`: the fill, and the outline just outside the target.
                choice.bg(self.color("list.inactiveSelectionBackground")).child(div().absolute().top(px(-1.)).left(px(-1.)).size(px(CHOICE + 2.)).rounded(px(CHOICE_RADIUS + 1.)).border_1().border_color(focus_border))
            })
            .when(checked, |choice| choice.child(current_marker(self.color("inputOption.activeBorder"))))
            .on_click(cx.listener(move |workbench, _: &gpui::ClickEvent, window, cx| workbench.activate_appearance_choice(row, index, true, window, cx)))
            .into_any_element()
    }
}
