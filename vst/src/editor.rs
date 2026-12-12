#![allow(non_snake_case)]

use crate::engine::{self, GATES, Gate, PITCH_VOICE_FIELD, SysExMode};
use crate::midi;
use crate::plugin::EditorState;
use gpui::{prelude::*, *};
use gpui_platform_macos::MacPlatform;
use objc2::{
    msg_send,
    runtime::{AnyObject, Bool},
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::cell::RefCell;
use std::ffi::{CStr, c_void};
use std::ptr;
use std::rc::Rc;
use std::sync::{Arc, atomic::Ordering::Relaxed};
use std::time::{Duration, Instant};
use vst3::{Class, ComPtr, ComWrapper, Steinberg::*};

type Obj = *mut AnyObject;

const HEIGHT: i32 = 316;
const GUTTER: f32 = 16.;
const GATE_NUMBER_WIDTH: f32 = 32.;
const COLUMN_GAP: f32 = 2.;
const COLUMN_WIDTHS: [f32; 5] = [60., 97., 97., 60., 98.];
const METER_WIDTH: f32 = 6.;
const WIDTH: i32 = 494;
const CELL_HEIGHT: f32 = 28.;
const BG: u32 = 0x1a1a1e;
const CELL: u32 = 0x2d2d2d;
const TEXT: u32 = 0xb3b3b3;
const MUTED: u32 = 0x88888d;
const ORANGE: u32 = 0xe6802e;
const MODE_COLORS: [u32; 5] = [0x64c67b, 0x77b4e8, 0xe1b478, MUTED, 0xc8a0f0];
const METER_COLORS: [u32; 5] = [0x61936f, 0x678ba9, 0xa38a66, MUTED, 0x917bad];
const COLUMNS: [&str; 6] = ["#", "Gate Ch", "Note", "DAC Mode", "DAC Ch", "Control"];

fn cell_label(field: usize, value: i32) -> String {
    if field == 4 {
        format!("CC {value}")
    } else {
        engine::label(field, value)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Panel {
    Closed,
    Settings,
}

const MENU_ROW_HEIGHT: f32 = 22.;
const MENU_VISIBLE_ROWS: i32 = 6;

struct Dropdown {
    gate: usize,
    field: usize,
    column: usize,
    cursor: i32,
    values: Vec<i32>,
    scroll: ScrollHandle,
}

impl Dropdown {
    fn keep_cursor_visible(&self) {
        self.scroll.scroll_to_item(self.cursor as usize);
    }
}

struct Editor {
    state: Arc<EditorState>,
    panel: Panel,
    dropdown: Option<Dropdown>,
    ports: Vec<(u32, String)>,
    gates: [Gate; GATES],
    automation: [u16; GATES],
    levels: [u8; GATES],
    drag: Option<(usize, Pixels, f64)>,
    endpoint: u32,
    sysex_mode: SysExMode,
    indicators: [Option<Instant>; 2],
    focus: FocusHandle,
}

impl Editor {
    fn new(state: Arc<EditorState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let poll = async move |view: WeakEntity<Self>, cx: &mut AsyncWindowContext| loop {
            cx.background_executor()
                .timer(Duration::from_millis(33))
                .await;
            if view.update(cx, |this, cx| this.refresh(cx)).is_err() {
                break;
            }
        };
        cx.spawn_in(window, poll).detach();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let gates = *state.gates.lock().unwrap();
        let automation = *state.automation.lock().unwrap();
        cx.on_release(|this, _| this.finish_drag()).detach();
        let endpoint = state.endpoint.load(Relaxed);
        let sysex_mode = state.sysex_mode();
        Self {
            state,
            panel: Panel::Closed,
            dropdown: None,
            ports: Vec::new(),
            gates,
            automation,
            levels: [0; GATES],
            drag: None,
            endpoint,
            sysex_mode,
            indicators: [None; 2],
            focus,
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let gates = *self.state.gates.lock().unwrap();
        let automation = *self.state.automation.lock().unwrap();
        let endpoint = self.state.endpoint.load(Relaxed);
        let sysex_mode = self.state.sysex_mode();
        let levels = self.state.levels();
        let activity = self.state.activity.swap(0, Relaxed);
        let now = Instant::now();
        let mut dirty = self.gates != gates
            || self.endpoint != endpoint
            || self.sysex_mode != sysex_mode
            || self.automation != automation
            || self.levels != levels;
        self.levels = levels;
        self.automation = automation;
        if self.dropdown.as_ref().is_some_and(|menu| {
            let old = self.gates[menu.gate];
            let new = gates[menu.gate];
            Self::column_field(new, menu.column) != Some(menu.field)
                || menu.field == 3 && old.mpe_channel().is_some() != new.mpe_channel().is_some()
        }) {
            self.dropdown = None;
            dirty = true;
        }
        self.gates = gates;
        self.endpoint = endpoint;
        self.sysex_mode = sysex_mode;
        for (i, lamp) in self.indicators.iter_mut().enumerate() {
            if activity & (1 << i) != 0 {
                dirty |= lamp.is_none();
                *lamp = Some(now + Duration::from_millis(150));
            } else if lamp.is_some_and(|until| until <= now) {
                dirty = true;
                *lamp = None;
            }
        }
        if dirty {
            cx.notify();
        }
    }

    fn show_panel(&mut self, panel: Panel, cx: &mut Context<Self>) {
        if panel == Panel::Settings && self.panel != Panel::Settings {
            self.ports = midi::destinations();
        }
        self.panel = panel;
        self.dropdown = None;
        cx.notify();
    }

    fn choose(&mut self, gate: usize, field: usize, value: i32, cx: &mut Context<Self>) {
        self.state.edit(gate, field, value);
        self.gates[gate].0[field] = value;
        self.dropdown = None;
        cx.notify();
    }

    fn column_field(gate: Gate, column: usize) -> Option<usize> {
        match (column, gate.0[2]) {
            (0 | 1, _) if gate.mpe_channel().is_some() => None,
            (3, 1 | 2) | (4, 2) | (0..=2, _) => Some(column),
            (4, 1) => Some(PITCH_VOICE_FIELD),
            _ => None,
        }
    }

    fn cell_value(gate: Gate, field: usize) -> i32 {
        if field == 3 && gate.mpe_channel().is_some() {
            gate.mpe_manager()
        } else {
            gate.0[field]
        }
    }

    fn toggle_dropdown(
        &mut self,
        gate: usize,
        column: usize,
        field: usize,
        cx: &mut Context<Self>,
    ) {
        if self
            .dropdown
            .as_ref()
            .is_some_and(|menu| (menu.gate, menu.field) == (gate, field))
        {
            self.dropdown = None;
        } else {
            let config = self.gates[gate];
            let values = if field == 3 && config.mpe_channel().is_some() {
                vec![0, 15]
            } else {
                engine::RANGES[field].clone().collect()
            };
            let selected = Self::cell_value(config, field);
            let cursor = values
                .iter()
                .position(|&value| value == selected)
                .unwrap_or(0) as i32;
            let menu = Dropdown {
                gate,
                field,
                column,
                cursor,
                values,
                scroll: ScrollHandle::new(),
            };
            menu.keep_cursor_visible();
            self.dropdown = Some(menu);
        }
        cx.notify();
    }

    fn finish_drag(&mut self) {
        if let Some((gate, _, _)) = self.drag.take() {
            self.state.end_dac(gate);
        }
    }

    fn drag_dac(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some((gate, y, value)) = &mut self.drag else {
            return;
        };
        let scale = if event.modifiers.shift {
            f64::from(engine::DAC_MAX)
        } else {
            160.
        };
        *value = (*value + f64::from(*y - event.position.y) / scale).clamp(0., 1.);
        *y = event.position.y;
        let code = engine::dac_code(*value);
        if self.automation[*gate] != code {
            self.automation[*gate] = code;
            self.state.edit_dac(*gate, code);
            cx.notify();
        }
    }

    fn dac_control(&self, gate: usize, cx: &Context<Self>) -> impl IntoElement + use<> {
        let value = engine::dac_normalized(self.automation[gate]);
        let color = MODE_COLORS[engine::AUTOMATION as usize];
        tile(format!("{:.2}%", value * 100.), CELL, color)
            .id(("automation", gate))
            .w(px(COLUMN_WIDTHS[4]))
            .flex_none()
            .cursor(CursorStyle::ResizeUpDown)
            .hover(|s| s.bg(rgb(0x3d3d3d)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.finish_drag();
                    this.dropdown = None;
                    let code = this.state.begin_dac(gate);
                    this.automation[gate] = code;
                    this.drag = Some((gate, event.position.y, engine::dac_normalized(code)));
                    cx.notify();
                    cx.stop_propagation();
                }),
            )
    }

    fn row(&self, gate: usize, cx: &Context<Self>) -> impl IntoElement + use<> {
        let config = self.gates[gate];
        let mode = config.0[2];
        div()
            .h(px(CELL_HEIGHT))
            .flex()
            .gap(px(COLUMN_GAP))
            .child(
                tile((gate + 1).to_string(), CELL, TEXT)
                    .w(px(GATE_NUMBER_WIDTH))
                    .flex_none()
                    .text_size(px(13.))
                    .font_weight(FontWeight::BOLD),
            )
            .children((0..5).map(|column| {
                if column == 4 && mode == engine::AUTOMATION {
                    return self.dac_control(gate, cx).into_any_element();
                }
                if let Some(member) = config.mpe_channel().filter(|_| column < 2) {
                    let value = if column == 0 { member } else { -1 };
                    return tile(engine::label(column, value), CELL, MUTED)
                        .w(px(COLUMN_WIDTHS[column]))
                        .flex_none()
                        .into_any_element();
                }
                let Some(field) = Self::column_field(config, column) else {
                    return div()
                        .w(px(COLUMN_WIDTHS[column]))
                        .flex_none()
                        .into_any_element();
                };
                let value = Self::cell_value(config, field);
                let color = if field >= 2 {
                    MODE_COLORS[mode as usize]
                } else {
                    TEXT
                };
                let menu = self
                    .dropdown
                    .as_ref()
                    .filter(|menu| (menu.gate, menu.field) == (gate, field));
                tile(cell_label(field, value), CELL, color)
                    .id(("cell", gate * 5 + column))
                    .relative()
                    .w(px(COLUMN_WIDTHS[column]))
                    .flex_none()
                    .cursor_pointer()
                    .when(menu.is_some(), |cell| cell.bg(rgb(0x3d3d3d)))
                    .hover(|s| s.bg(rgb(0x3d3d3d)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_dropdown(gate, column, field, cx);
                        cx.stop_propagation();
                    }))
                    .child(
                        div()
                            .absolute()
                            .right(px(5.))
                            .text_size(px(8.))
                            .text_color(rgb(MUTED))
                            .child("▾"),
                    )
                    .when_some(menu, |cell, menu| {
                        cell.child(self.dropdown_menu(menu, color, cx))
                    })
                    .into_any_element()
            }))
            .when(mode != 3, |row| {
                let level = if mode == engine::AUTOMATION {
                    engine::dac_normalized(self.automation[gate]) as f32
                } else {
                    f32::from(self.levels[gate]) / 255.
                };
                let height = (level * CELL_HEIGHT).round().max(1.);
                row.child(
                    div()
                        .relative()
                        .w(px(METER_WIDTH))
                        .flex_none()
                        .rounded(px(2.))
                        .bg(rgb(0x323236))
                        .when(level > 0., |track| {
                            track.child(
                                div()
                                    .absolute()
                                    .bottom_0()
                                    .w_full()
                                    .h(px(height))
                                    .rounded_b(px(height.min(2.)))
                                    .when(height == CELL_HEIGHT, |bar| bar.rounded_t(px(2.)))
                                    .bg(rgb(METER_COLORS[mode as usize])),
                            )
                        }),
                )
            })
    }

    fn dropdown_menu(
        &self,
        menu: &Dropdown,
        color: u32,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let Dropdown {
            gate,
            field,
            column,
            cursor,
            values,
            scroll,
        } = menu;
        let (gate, field, column, cursor) = (*gate, *field, *column, *cursor as usize);
        let selected = Self::cell_value(self.gates[gate], field);
        let width = px(COLUMN_WIDTHS[column]);
        let height = px(values.len().min(MENU_VISIBLE_ROWS as usize) as f32 * MENU_ROW_HEIGHT);
        let menu_height = height + px(8.);
        let top = if gate >= 3 {
            -menu_height - px(4.)
        } else {
            px(CELL_HEIGHT + 4.)
        };
        deferred(
            div().absolute().left_0().top(top).w(width).child(
                div()
                    .id(("dropdown", gate * 5 + column))
                    .occlude()
                    .w_full()
                    .h(menu_height)
                    .p(px(3.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(rgb(0x48484c))
                    .bg(rgb(BG))
                    .child(
                        div()
                            .id("options")
                            .h(height)
                            .overflow_y_scroll()
                            .track_scroll(scroll)
                            .flex()
                            .flex_col()
                            .children(values.iter().copied().enumerate().map(|(index, value)| {
                                let active = value == selected;
                                let foreground = if field == 2 {
                                    MODE_COLORS[value as usize]
                                } else {
                                    color
                                };
                                tile(
                                    cell_label(field, value),
                                    if active {
                                        ORANGE
                                    } else if index == cursor {
                                        0x434348
                                    } else {
                                        CELL
                                    },
                                    if active { BG } else { foreground },
                                )
                                .id(("option", index))
                                .h(px(MENU_ROW_HEIGHT))
                                .flex_none()
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(0x525258)).text_color(rgb(0xffffff)))
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.choose(gate, field, value, cx);
                                        cx.stop_propagation();
                                    },
                                ))
                            })),
                    ),
            ),
        )
    }

    fn dropdown_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let Some(menu) = self.dropdown.as_mut() else {
            return false;
        };
        let max = menu.values.len() as i32 - 1;
        menu.cursor = match key {
            "up" => (menu.cursor - 1).max(0),
            "down" => (menu.cursor + 1).min(max),
            "home" => 0,
            "end" => max,
            "enter" => {
                let (gate, field) = (menu.gate, menu.field);
                let value = menu.values[menu.cursor as usize];
                self.choose(gate, field, value, cx);
                return true;
            }
            _ => return false,
        };
        menu.keep_cursor_visible();
        cx.notify();
        true
    }
}

fn tile(label: impl Into<SharedString>, background: u32, foreground: u32) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(3.))
        .bg(rgb(background))
        .text_color(rgb(foreground))
        .child(label.into())
}

impl Render for Editor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("editor")
            .track_focus(&self.focus)
            .size_full()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .font_family("Menlo")
            .text_size(px(10.))
            .px(px(GUTTER))
            .pt(px(12.))
            .pb(px(GUTTER))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.finish_drag()),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.finish_drag()),
            )
            .when(
                self.gates.iter().any(|g| g.0[2] == engine::AUTOMATION),
                |root| {
                    let drag = cx.listener(|this, event, _, cx| this.drag_dac(event, cx));
                    root.child(
                        canvas(
                            |_, _, _| (),
                            move |_, _, window, _| {
                                window.on_mouse_event(
                                    move |event: &MouseMoveEvent, phase, window, cx| {
                                        if phase == DispatchPhase::Capture && event.dragging() {
                                            drag(event, window, cx);
                                        }
                                    },
                                );
                            },
                        )
                        .absolute(),
                    )
                },
            )
            .on_click(cx.listener(|this, _, _, cx| {
                if this.dropdown.take().is_some() {
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                let key = event.keystroke.key.as_str();
                if key == "escape" && (this.panel != Panel::Closed || this.dropdown.is_some()) {
                    this.show_panel(Panel::Closed, cx);
                    cx.stop_propagation();
                } else if this.dropdown_key(key, cx) {
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(24.))
                    .child(
                        div()
                            .text_color(rgb(0xffffff))
                            .text_size(px(16.))
                            .font_weight(FontWeight::BOLD)
                            .child("tram8+"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .children(["I", "O"].into_iter().enumerate().map(|(i, label)| {
                                let active = self.indicators[i].is_some();
                                tile(
                                    label,
                                    if active { TEXT } else { BG },
                                    if active { BG } else { MUTED },
                                )
                                .size(px(16.))
                                .pl(px(1.))
                                .pt(px(1.))
                                .line_height(px(13.))
                                .border_1()
                                .border_color(rgb(0x555555))
                            }))
                            .child(
                                div()
                                    .id("settings")
                                    .cursor_pointer()
                                    .ml(px(6.))
                                    .px(px(4.))
                                    .rounded(px(3.))
                                    .when(self.panel == Panel::Settings, |d| d.bg(rgb(CELL)))
                                    .hover(|s| s.bg(rgb(CELL)))
                                    .child("Settings")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let panel = if this.panel == Panel::Settings {
                                            Panel::Closed
                                        } else {
                                            Panel::Settings
                                        };
                                        this.show_panel(panel, cx);
                                    })),
                            ),
                    ),
            )
            .child(div().h(px(1.)).bg(rgb(0x373737)).my(px(5.)))
            .when(self.panel == Panel::Closed, |d| {
                d.child(
                    div()
                        .flex()
                        .gap(px(COLUMN_GAP))
                        .h(px(13.))
                        .mb(px(2.))
                        .text_size(px(9.))
                        .text_color(rgb(MUTED))
                        .children(COLUMNS.into_iter().enumerate().map(|(i, title)| {
                            div()
                                .pl(px(4.))
                                .w(px(if i == 0 {
                                    GATE_NUMBER_WIDTH
                                } else {
                                    COLUMN_WIDTHS[i - 1]
                                }))
                                .flex_none()
                                .child(title)
                        })),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .children((0..GATES).map(|gate| self.row(gate, cx))),
                )
            })
            .map(|d| match self.panel {
                Panel::Closed => d,
                Panel::Settings => {
                    d.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .mb(px(4.))
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .child(div().text_color(rgb(MUTED)).child("SysEx updates"))
                                    .children(SysExMode::CHOICES.into_iter().enumerate().map(
                                        |(index, mode)| {
                                            let active = mode == self.sysex_mode;
                                            tile(
                                                mode.label(),
                                                if active { ORANGE } else { CELL },
                                                if active { BG } else { TEXT },
                                            )
                                            .id(("sysex-mode", index))
                                            .h(px(22.))
                                            .w(px(76.))
                                            .cursor_pointer()
                                            .hover(|s| s.bg(rgb(0x454545)))
                                            .on_click(
                                                cx.listener(move |this, _, _, cx| {
                                                    this.state.edit_sysex_mode(mode);
                                                    this.sysex_mode = mode;
                                                    cx.notify();
                                                }),
                                            )
                                        },
                                    )),
                            )
                            .child(div().text_color(rgb(MUTED)).child("MIDI Output"))
                            .child(
                                div()
                                    .id("midi-outputs")
                                    .max_h(px(8. * 24.))
                                    .overflow_y_scroll()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .children(
                                        std::iter::once((0, "(none)"))
                                            .chain(
                                                self.ports
                                                    .iter()
                                                    .map(|(id, name)| (*id, name.as_str())),
                                            )
                                            .map(|(endpoint, name)| {
                                                let active = endpoint == self.endpoint;
                                                tile(
                                                    name.to_owned(),
                                                    if active { ORANGE } else { CELL },
                                                    if active { BG } else { TEXT },
                                                )
                                                .id(("port", endpoint as usize))
                                                .h(px(22.))
                                                .flex_none()
                                                .cursor_pointer()
                                                .hover(|s| s.bg(rgb(0x454545)))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.state.select(endpoint);
                                                    this.endpoint = endpoint;
                                                    this.show_panel(Panel::Closed, cx);
                                                }))
                                            }),
                                    ),
                            ),
                    )
                }
            })
    }
}

fn bounds() -> WindowBounds {
    WindowBounds::Windowed(Bounds::new(
        point(px(0.), px(0.)),
        size(px(WIDTH as f32), px(HEIGHT as f32)),
    ))
}

pub fn preview() {
    Application::with_platform(Rc::new(MacPlatform::new(false))).run(|cx| {
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(WIDTH as f32), px(HEIGHT as f32)),
                cx,
            ))),
            titlebar: Some(TitlebarOptions {
                title: Some("tram8+".into()),
                ..Default::default()
            }),
            is_resizable: false,
            ..Default::default()
        };
        cx.open_window_sync(options, |window, cx| {
            cx.new(|cx| Editor::new(Arc::default(), window, cx))
        })
        .expect("open GPUI preview");
        cx.activate(true);
    });
}

struct Mounted {
    app: AsyncApp,
    window: WindowHandle<Editor>,
}

struct PlugView {
    state: Arc<EditorState>,
    mounted: RefCell<Option<Mounted>>,
}

thread_local! {
    static GPUI: ApplicationHandle = Application::with_platform(Rc::new(MacPlatform::embedded()))
        .run_embedded(|_| {});
}

pub(crate) fn create(state: Arc<EditorState>) -> *mut IPlugView {
    if !is_main_thread() {
        return ptr::null_mut();
    }
    ComWrapper::new(PlugView {
        state,
        mounted: RefCell::new(None),
    })
    .to_com_ptr::<IPlugView>()
    .unwrap()
    .into_raw()
}

fn is_main_thread() -> bool {
    unsafe extern "C" {
        fn pthread_main_np() -> i32;
    }
    unsafe { pthread_main_np() != 0 }
}

fn rect() -> ViewRect {
    ViewRect {
        left: 0,
        top: 0,
        right: WIDTH,
        bottom: HEIGHT,
    }
}

fn native_view(window: &Window) -> Option<Obj> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::AppKit(handle) => Some(handle.ns_view.as_ptr().cast()),
        _ => None,
    }
}

impl PlugView {
    fn unmount(&self) {
        let mounted = self.mounted.borrow_mut().take();
        if let Some(Mounted { mut app, window }) = mounted {
            let _ = window.update(&mut app, |_, window, _| {
                window.remove_window();
            });
        }
    }
}

impl Drop for PlugView {
    fn drop(&mut self) {
        self.unmount();
    }
}

impl Class for PlugView {
    type Interfaces = (IPlugView,);
}

impl IPlugViewTrait for PlugView {
    unsafe fn isPlatformTypeSupported(&self, kind: FIDString) -> tresult {
        unsafe {
            if !kind.is_null() && CStr::from_ptr(kind) == c"NSView" {
                kResultOk
            } else {
                kResultFalse
            }
        }
    }
    unsafe fn attached(&self, parent: *mut c_void, kind: FIDString) -> tresult {
        unsafe {
            if !is_main_thread()
                || parent.is_null()
                || self.isPlatformTypeSupported(kind) != kResultOk
            {
                return kInvalidArgument;
            }
            self.unmount();
            self.state.editor_opened();
            let opts = WindowOptions {
                window_bounds: Some(bounds()),
                titlebar: None,
                show: false,
                focus: false,
                is_resizable: false,
                ..Default::default()
            };
            let mounted = GPUI.with(|app| {
                app.update(|cx| {
                    let handle = MacPlatform::with_parent(parent, || {
                        cx.open_window_sync(opts, |window, cx| {
                            cx.new(|cx| Editor::new(self.state.clone(), window, cx))
                        })
                    })
                    .ok()?;
                    Some(Mounted {
                        app: cx.to_async(),
                        window: handle,
                    })
                })
            });
            *self.mounted.borrow_mut() = mounted;
            if self.mounted.borrow().is_some() {
                kResultOk
            } else {
                kResultFalse
            }
        }
    }
    unsafe fn removed(&self) -> tresult {
        if !is_main_thread() {
            return kResultFalse;
        }
        self.unmount();
        kResultOk
    }
    unsafe fn onWheel(&self, _: f32) -> tresult {
        kResultFalse
    }
    unsafe fn onKeyDown(&self, _: char16, _: i16, _: i16) -> tresult {
        kResultFalse
    }
    unsafe fn onKeyUp(&self, _: char16, _: i16, _: i16) -> tresult {
        kResultFalse
    }
    unsafe fn getSize(&self, out: *mut ViewRect) -> tresult {
        unsafe {
            let Some(out) = out.as_mut() else {
                return kInvalidArgument;
            };
            *out = rect();
            kResultOk
        }
    }
    unsafe fn onSize(&self, new: *mut ViewRect) -> tresult {
        unsafe {
            let Some(new) = new.as_ref() else {
                return kInvalidArgument;
            };
            if new.right.saturating_sub(new.left) != WIDTH
                || new.bottom.saturating_sub(new.top) != HEIGHT
            {
                return kResultFalse;
            }
            kResultOk
        }
    }
    unsafe fn onFocus(&self, state: TBool) -> tresult {
        if state != 0 {
            let view = self.mounted.borrow_mut().as_mut().and_then(|m| {
                m.window
                    .update(&mut m.app, |_, window, _| native_view(window))
                    .ok()
                    .flatten()
            });
            if let Some(view) = view {
                let window: Obj = msg_send![view, window];
                if !window.is_null() {
                    let _: Bool = msg_send![window, makeFirstResponder: view];
                }
            }
        }
        kResultOk
    }
    unsafe fn setFrame(&self, _: *mut IPlugFrame) -> tresult {
        kResultOk
    }
    unsafe fn canResize(&self) -> tresult {
        kResultFalse
    }
    unsafe fn checkSizeConstraint(&self, out: *mut ViewRect) -> tresult {
        unsafe {
            let Some(out) = out.as_mut() else {
                return kInvalidArgument;
            };
            *out = rect();
            kResultOk
        }
    }
}

#[doc(hidden)]
pub fn smoke() {
    use objc2::{class, sel};
    use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
    const NIL: Obj = ptr::null_mut();
    use std::cell::Cell;

    struct HostFrame {
        requests: Cell<usize>,
    }
    impl Class for HostFrame {
        type Interfaces = (IPlugFrame,);
    }
    impl IPlugFrameTrait for HostFrame {
        unsafe fn resizeView(&self, _: *mut IPlugView, _: *mut ViewRect) -> tresult {
            self.requests.set(self.requests.get() + 1);
            kResultFalse
        }
    }

    unsafe fn run_events() {
        unsafe {
            let date: Obj = msg_send![class!(NSDate), dateWithTimeIntervalSinceNow: 0.08f64];
            let run_loop: Obj = msg_send![class!(NSRunLoop), currentRunLoop];
            let _: () = msg_send![run_loop, runUntilDate: date];
        }
    }

    unsafe fn click(window: Obj, child: Obj, x: f64, y: f64) {
        unsafe {
            drag(window, child, x, y, y);
        }
    }

    unsafe fn drag(window: Obj, child: Obj, x: f64, start: f64, end: f64) {
        unsafe {
            let frame: NSRect = msg_send![child, frame];
            let window_number: isize = msg_send![window, windowNumber];
            for (kind, selector, y) in [
                (1usize, sel!(mouseDown:), start),
                (6, sel!(mouseDragged:), end),
                (2, sel!(mouseUp:), end),
            ] {
                if kind == 6 && start == end {
                    continue;
                }
                let position: NSPoint = msg_send![child, convertPoint: NSPoint::new(x, frame.size.height - y), toView: NIL];
                let event: Obj = msg_send![class!(NSEvent),
                mouseEventWithType: kind, location: position, modifierFlags: 0usize, timestamp: 0f64,
                windowNumber: window_number, context: NIL, eventNumber: 0isize,
                clickCount: 1isize, pressure: 1f32];
                let _: Obj = msg_send![child, performSelector: selector, withObject: event];
            }
        }
    }

    unsafe fn key(window: Obj, child: Obj, text: &str, key_code: u16) {
        unsafe {
            let characters = NSString::from_str(text);
            let window_number: isize = msg_send![window, windowNumber];
            let event: Obj = msg_send![class!(NSEvent),
            keyEventWithType: 10usize, location: NSPoint::new(0., 0.), modifierFlags: 0usize,
            timestamp: 0f64, windowNumber: window_number, context: NIL, characters: &*characters,
            charactersIgnoringModifiers: &*characters, isARepeat: Bool::NO, keyCode: key_code];
            let _: () = msg_send![child, keyDown: event];
        }
    }

    // Exercise the plugin editor in an AppKit run loop with a non-zero view offset.
    unsafe {
        let pool: Obj = msg_send![class!(NSAutoreleasePool), new];
        let app: Obj = msg_send![class!(NSApplication), sharedApplication];
        let _: () = msg_send![app, finishLaunching];
        let window: Obj = msg_send![class!(NSWindow), alloc];
        let bounds = NSRect::new(NSPoint::new(100., 100.), NSSize::new(640., 680.));
        let window: Obj = msg_send![window, initWithContentRect: bounds,
            styleMask: 1usize, backing: 2usize, defer: Bool::NO];
        let _: () = msg_send![window, setReleasedWhenClosed: Bool::NO];
        let content: Obj = msg_send![window, contentView];
        let parent: Obj = msg_send![class!(NSView), alloc];
        let frame = NSRect::new(NSPoint::new(25., 19.), NSSize::new(f64::from(WIDTH), 640.));
        let parent: Obj = msg_send![parent, initWithFrame: frame];
        let _: () = msg_send![content, addSubview: parent];
        let _: () = msg_send![window, makeKeyAndOrderFront: NIL];
        let before: Obj = msg_send![app, delegate];
        let state = Arc::new(EditorState::default());
        let view = ComPtr::from_raw(create(state.clone())).unwrap();
        let host = ComWrapper::new(HostFrame {
            requests: Cell::new(0),
        });
        let frame = host.to_com_ptr::<IPlugFrame>().unwrap();
        assert_eq!(view.setFrame(frame.as_ptr()), kResultOk);
        let mut size = rect();
        assert_eq!(view.canResize(), kResultFalse);
        assert_eq!(view.getSize(&mut size), kResultOk);
        assert_eq!(size.bottom, HEIGHT);
        assert_eq!(size.right, WIDTH);
        let columns = GATE_NUMBER_WIDTH + COLUMN_WIDTHS.iter().sum::<f32>() + METER_WIDTH;
        assert_eq!(columns + 6. * COLUMN_GAP + 2. * GUTTER, WIDTH as f32);
        for _ in 0..2 {
            state.edit_sysex_mode(SysExMode::FixedSize);
            state.gates.lock().unwrap()[0].0[0] = -1;
            state.gates.lock().unwrap()[0].0[1] = 60;
            state.gates.lock().unwrap()[0].0[2] = 0;
            assert_eq!(view.attached(parent.cast(), c"NSView".as_ptr()), kResultOk);
            let views: Obj = msg_send![parent, subviews];
            let count: usize = msg_send![views, count];
            assert_eq!(count, 1);
            let child: Obj = msg_send![views, objectAtIndex: 0usize];
            let _: Bool = msg_send![window, makeFirstResponder: child];
            run_events();
            let opened = Instant::now();
            click(window, child, 80., 78.);
            run_events();
            assert!(
                opened.elapsed() < Duration::from_millis(350),
                "channel dropdown took {:?}",
                opened.elapsed()
            );
            let child_frame: NSRect = msg_send![child, frame];
            assert_eq!(child_frame.size.height, f64::from(HEIGHT));
            assert_eq!(child_frame.size.width, f64::from(WIDTH));
            click(window, child, 80., 131.);
            assert_eq!(state.gates.lock().unwrap()[0].0[0], 0);
            assert_eq!(state.gates.lock().unwrap()[2].0[0], -1);
            println!(
                "Channel dropdown opened and accepted input in {:?}",
                opened.elapsed()
            );
            run_events();
            click(window, child, 160., 78.);
            run_events();
            key(window, child, "\u{f701}", 125);
            key(window, child, "\r", 36);
            assert_eq!(state.gates.lock().unwrap()[0].0[1], 61);
            run_events();
            click(window, child, 160., 78.);
            run_events();
            click(window, child, 29., 42.);
            key(window, child, "\u{f701}", 125);
            key(window, child, "\r", 36);
            assert_eq!(state.gates.lock().unwrap()[0].0[1], 61);
            click(window, child, 260., 78.);
            run_events();
            click(window, child, 260., 128.);
            assert_eq!(state.gates.lock().unwrap()[0].0[2], 1);
            run_events();
            click(window, child, 421., 78.);
            run_events();
            key(window, child, "\u{f701}", 125);
            key(window, child, "\r", 36);
            assert_eq!(state.gates.lock().unwrap()[0].0[PITCH_VOICE_FIELD], 1);
            run_events();
            click(window, child, 340., 78.);
            run_events();
            key(window, child, "\u{f72b}", 119);
            key(window, child, "\r", 36);
            assert_eq!(state.gates.lock().unwrap()[0].0[3], 15);
            run_events();
            click(window, child, 260., 78.);
            run_events();
            click(window, child, 260., 150.);
            assert_eq!(state.gates.lock().unwrap()[0].0[2], 2);
            run_events();
            click(window, child, 421., 78.);
            run_events();
            key(window, child, "\u{f72b}", 119);
            key(window, child, "\r", 36);
            assert_eq!(state.gates.lock().unwrap()[0].0[4], 127);
            assert_eq!(state.gates.lock().unwrap()[0].0[PITCH_VOICE_FIELD], 1);
            state.gates.lock().unwrap()[0].0[PITCH_VOICE_FIELD] = 0;
            run_events();
            click(window, child, 260., 78.);
            run_events();
            key(window, child, "\u{f72b}", 119);
            key(window, child, "\r", 36);
            assert_eq!(state.gates.lock().unwrap()[0].0[2], engine::AUTOMATION);
            state.automation.lock().unwrap()[0] = 0;
            run_events();
            drag(window, child, 421., 78., 38.);
            assert_eq!(state.automation.lock().unwrap()[0], engine::dac_code(0.25));
            drag(window, child, 421., 78., -88.);
            assert_eq!(state.automation.lock().unwrap()[0], engine::DAC_MAX);
            run_events();
            click(window, child, 80., 292.);
            run_events();
            click(window, child, 80., 173.);
            assert_eq!(state.gates.lock().unwrap()[7].0[0], 0);
            click(window, child, 450., 24.);
            run_events();
            click(window, child, 136., 57.);
            assert_eq!(state.sysex_mode(), SysExMode::Efficient);
            for _ in 0..32 {
                click(window, child, 450., 24.);
            }
            run_events();
            click(window, child, 216., 57.);
            assert_eq!(state.sysex_mode(), SysExMode::FixedSize);
            for _ in 0..8 {
                click(window, child, 450., 24.);
                run_events();
                let frame: NSRect = msg_send![child, frame];
                assert_eq!(frame.size.height, f64::from(HEIGHT));
            }
            click(window, child, 450., 24.);
            run_events();
            assert_eq!(host.requests.get(), 0);
            assert_eq!(view.getSize(&mut size), kResultOk);
            assert_eq!(size.bottom, HEIGHT);
            assert_eq!(view.removed(), kResultOk);
            let views: Obj = msg_send![parent, subviews];
            let count: usize = msg_send![views, count];
            assert_eq!(count, 0);
        }
        let after: Obj = msg_send![app, delegate];
        assert_eq!(before, after);
        assert_eq!(view.setFrame(ptr::null_mut()), kResultOk);
        let _: () = msg_send![window, orderOut: NIL];
        let _: () = msg_send![parent, release];
        let _: () = msg_send![window, release];
        let _: () = msg_send![pool, drain];
    }
    println!("GPUI dropdowns, DAC drags and rapid Settings clicks passed");
}
