#![allow(deprecated, non_snake_case, unexpected_cfgs)]

use crate::engine::{self, Gate, SysExMode, GATES};
use crate::midi;
use crate::plugin::EditorState;
use cocoa::base::{id, nil};
use cocoa::foundation::{NSPoint, NSRect, NSSize};
use gpui::{prelude::*, *};
use objc::{msg_send, sel, sel_impl};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::cell::{Cell, RefCell};
use std::ffi::{c_void, CStr};
use std::ptr;
use std::rc::Rc;
use std::sync::{atomic::Ordering::Relaxed, Arc};
use std::time::{Duration, Instant};
use vst3::{Class, ComPtr, ComRef, ComWrapper, Steinberg::*};

const WIDTH: i32 = 560;
const HEIGHT: i32 = 316;
const BG: u32 = 0x1a1a1e;
const CELL: u32 = 0x2d2d2d;
const TEXT: u32 = 0xb3b3b3;
const MUTED: u32 = 0x88888d;
const ORANGE: u32 = 0xe6802e;
const MODE_COLORS: [u32; 4] = [0x64c67b, 0x77b4e8, 0xe1b478, MUTED];
const COLUMNS: [&str; 6] = ["#", "Ch", "Note", "DAC", "DAC Ch", "DAC Val"];
type Resize = dyn Fn(i32, &mut Window, &mut Context<Editor>);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Panel {
    Closed,
    Settings,
    Picker(usize, usize),
}

struct Editor {
    state: Arc<EditorState>,
    panel: Panel,
    requested_panel: Panel,
    ports: Vec<(u32, String)>,
    gates: [Gate; GATES],
    endpoint: u32,
    sysex_mode: SysExMode,
    indicators: [Option<Instant>; 2],
    focus: FocusHandle,
    resize: Rc<Resize>,
}

impl Editor {
    fn new(
        state: Arc<EditorState>,
        window: &mut Window,
        cx: &mut Context<Self>,
        resize: impl Fn(i32, &mut Window, &mut Context<Self>) + 'static,
    ) -> Self {
        let poll = async move |view: WeakEntity<Self>, cx: &mut AsyncWindowContext| loop {
            Timer::after(Duration::from_millis(33)).await;
            if view.update(cx, |this, cx| this.refresh(cx)).is_err() {
                break;
            }
        };
        cx.spawn_in(window, poll).detach();
        cx.observe_window_bounds(window, Self::apply_panel).detach();
        let focus = cx.focus_handle();
        window.focus(&focus);
        let gates = *state.gates.lock().unwrap();
        let endpoint = state.endpoint.load(Relaxed);
        let sysex_mode = state.sysex_mode();
        Self {
            state,
            panel: Panel::Closed,
            requested_panel: Panel::Closed,
            ports: midi::destinations(),
            gates,
            endpoint,
            sysex_mode,
            indicators: [None; 2],
            focus,
            resize: Rc::new(resize),
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let gates = *self.state.gates.lock().unwrap();
        let endpoint = self.state.endpoint.load(Relaxed);
        let sysex_mode = self.state.sysex_mode();
        let activity = self.state.activity.swap(0, Relaxed);
        let now = Instant::now();
        let mut dirty =
            self.gates != gates || self.endpoint != endpoint || self.sysex_mode != sysex_mode;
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

    fn panel_height(&self, panel: Panel) -> i32 {
        HEIGHT
            + match panel {
                Panel::Closed => 0,
                Panel::Settings => (self.ports.len() as i32 + 1).min(9) * 24 + 60,
                Panel::Picker(_, 1) => 278,
                Panel::Picker(_, 4) => 196,
                Panel::Picker(..) => 48,
            }
    }

    fn apply_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The host may paint between the request and the native view changing size.
        if self.panel != self.requested_panel
            && window.viewport_size().height == px(self.panel_height(self.requested_panel) as f32)
        {
            self.panel = self.requested_panel;
            cx.notify();
        }
    }

    fn show_panel(&mut self, panel: Panel, window: &mut Window, cx: &mut Context<Self>) {
        self.requested_panel = panel;
        self.apply_panel(window, cx);
        (self.resize.clone())(self.panel_height(panel), window, cx);
    }

    fn toggle_panel(&mut self, panel: Panel, window: &mut Window, cx: &mut Context<Self>) {
        let panel = if self.requested_panel == panel {
            Panel::Closed
        } else {
            panel
        };
        if panel == Panel::Settings {
            self.ports = midi::destinations();
        }
        self.show_panel(panel, window, cx);
    }

    fn set(&mut self, gate: usize, field: usize, value: i32, cx: &mut Context<Self>) {
        self.state.edit(gate, field, value);
        self.gates[gate].0[field] = value;
        cx.notify();
    }

    fn row(&self, gate: usize, cx: &Context<Self>) -> impl IntoElement {
        let values = self.gates[gate].0;
        let mode = values[2] as usize;
        let selected = matches!(self.panel, Panel::Picker(i, _) if i == gate);
        div()
            .h(px(28.))
            .flex()
            .gap(px(2.))
            .child(
                tile(
                    (gate + 1).to_string(),
                    if selected { ORANGE } else { CELL },
                    if selected { BG } else { TEXT },
                )
                .w(px(32.))
                .flex_none()
                .text_size(px(13.))
                .font_weight(FontWeight::BOLD),
            )
            .children(values.into_iter().enumerate().map(|(field, value)| {
                if field == 3 && !matches!(mode, 1 | 2) || field == 4 && mode != 2 {
                    return div().flex_1().into_any_element();
                }
                let color = if field >= 2 { MODE_COLORS[mode] } else { TEXT };
                let picker = Panel::Picker(gate, field);
                let editing = self.panel == picker;
                tile(
                    engine::label(field, value),
                    if editing { 0x444444 } else { CELL },
                    color,
                )
                .id(("cell", gate * 5 + field))
                .flex_1()
                .cursor_pointer()
                .hover(|s| s.bg(rgb(0x3d3d3d)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if field == 2 {
                        this.set(gate, field, (value + 1) % 4, cx);
                        if matches!(this.requested_panel, Panel::Picker(i, f) if i == gate && f >= 3) {
                            this.show_panel(Panel::Closed, window, cx);
                        }
                    } else {
                        this.toggle_panel(picker, window, cx);
                    }
                }))
                .into_any_element()
            }))
    }

    fn picker(&self, gate: usize, field: usize, cx: &Context<Self>) -> impl IntoElement {
        let (columns, count, name) = match field {
            0 => (17, 17, "Channel"),
            1 => (12, 129, "Note"),
            3 => (17, 17, "DAC Channel"),
            _ => (16, 128, "CC Number"),
        };
        let selected = self.gates[gate].0[field];
        div()
            .flex()
            .flex_col()
            .gap(px(1.))
            .pt(px(10.))
            .child(
                div()
                    .mb(px(4.))
                    .text_color(rgb(MUTED))
                    .child(format!("Gate {}  /  {name}", gate + 1)),
            )
            .when(field == 1, |panel| {
                panel.child(div().flex().children(engine::NOTE_NAMES.map(|n| {
                    div()
                        .flex_1()
                        .text_center()
                        .text_size(px(9.))
                        .text_color(rgb(MUTED))
                        .child(n)
                })))
            })
            .children((0..count).step_by(columns).map(|start| {
                div()
                    .flex()
                    .gap(px(1.))
                    .h(px(20.))
                    .children((start..start + columns).map(|i| {
                        if i >= count {
                            return div().flex_1().into_any_element();
                        }
                        let value =
                            if (field == 0 || field == 3) && i == 16 || field == 1 && i == 128 {
                                -1
                            } else {
                                i as i32
                            };
                        let label = if value < 0 {
                            "Any".into()
                        } else if field == 0 || field == 3 {
                            (value + 1).to_string()
                        } else {
                            value.to_string()
                        };
                        let active = value == selected;
                        tile(
                            label,
                            if active { ORANGE } else { CELL },
                            if active { BG } else { TEXT },
                        )
                        .flex_1()
                        .id(("choice", i))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(0x464646)))
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.set(gate, field, value, cx)),
                        )
                        .into_any_element()
                    }))
            }))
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
            .px(px(16.))
            .py(px(12.))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && this.requested_panel != Panel::Closed {
                    this.show_panel(Panel::Closed, window, cx);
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
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_panel(Panel::Settings, window, cx);
                                    })),
                            ),
                    ),
            )
            .child(div().h(px(1.)).bg(rgb(0x373737)).my(px(7.)))
            .child(
                div()
                    .flex()
                    .gap(px(2.))
                    .mb(px(2.))
                    .text_size(px(9.))
                    .text_color(rgb(MUTED))
                    .children(COLUMNS.into_iter().enumerate().map(|(i, title)| {
                        div()
                            .pl(px(4.))
                            .when(i == 0, |d| d.w(px(32.)).flex_none())
                            .when(i != 0, |d| d.flex_1())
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
            .map(|d| match self.panel {
                Panel::Closed => d,
                Panel::Picker(gate, field) => d.child(self.picker(gate, field, cx)),
                Panel::Settings => d.child(
                    div()
                        .pt(px(10.))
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
                                .max_h(px(9. * 24.))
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
                                            .on_click(
                                                cx.listener(move |this, _, window, cx| {
                                                    this.state.select(endpoint);
                                                    this.endpoint = endpoint;
                                                    this.show_panel(Panel::Closed, window, cx);
                                                }),
                                            )
                                        }),
                                ),
                        ),
                ),
            })
    }
}

fn bounds(height: i32) -> WindowBounds {
    WindowBounds::Windowed(Bounds::new(
        point(px(0.), px(0.)),
        size(px(WIDTH as f32), px(height as f32)),
    ))
}

pub fn preview() {
    Application::new().run(|cx| {
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(WIDTH as f32), px(HEIGHT as f32)),
                cx,
            ))),
            titlebar: Some(TitlebarOptions {
                title: Some("tram8+ GPUI Preview".into()),
                ..Default::default()
            }),
            is_resizable: false,
            ..Default::default()
        };
        cx.open_window(options, |window, cx| {
            cx.new(|cx| {
                Editor::new(Arc::default(), window, cx, |height, window, _| {
                    window.resize(size(px(WIDTH as f32), px(height as f32)));
                })
            })
        })
        .expect("open GPUI preview");
        cx.activate(true);
    });
}

struct ViewFrame {
    frame: Cell<*mut IPlugFrame>,
    view: Cell<*mut IPlugView>,
    height: Cell<i32>,
    pending_height: Cell<Option<i32>>,
}

struct Mounted {
    app: AsyncApp,
    window: WindowHandle<Editor>,
}

struct PlugView {
    state: Arc<EditorState>,
    frame: Rc<ViewFrame>,
    mounted: RefCell<Option<Mounted>>,
}

thread_local! {
    static GPUI: Application = Application::new();
}

pub(crate) fn create(state: Arc<EditorState>) -> *mut IPlugView {
    if !is_main_thread() {
        return ptr::null_mut();
    }
    let frame = Rc::new(ViewFrame {
        frame: Cell::new(ptr::null_mut()),
        view: Cell::new(ptr::null_mut()),
        height: Cell::new(HEIGHT),
        pending_height: Cell::new(None),
    });
    let wrapper = ComWrapper::new(PlugView {
        state,
        frame: frame.clone(),
        mounted: RefCell::new(None),
    });
    let view = wrapper.to_com_ptr::<IPlugView>().unwrap().into_raw();
    frame.view.set(view);
    view
}

fn is_main_thread() -> bool {
    extern "C" {
        fn pthread_main_np() -> i32;
    }
    unsafe { pthread_main_np() != 0 }
}

fn rect(height: i32) -> ViewRect {
    ViewRect {
        left: 0,
        top: 0,
        right: WIDTH,
        bottom: height,
    }
}

fn native_view(window: &Window) -> Option<id> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::AppKit(handle) => Some(handle.ns_view.as_ptr().cast()),
        _ => None,
    }
}

impl PlugView {
    fn unmount(&self) {
        self.frame.pending_height.set(None);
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
        self.frame.view.set(ptr::null_mut());
        self.unmount();
    }
}

impl Class for PlugView {
    type Interfaces = (IPlugView,);
}

impl IPlugViewTrait for PlugView {
    unsafe fn isPlatformTypeSupported(&self, kind: FIDString) -> tresult {
        if !kind.is_null() && CStr::from_ptr(kind) == c"NSView" {
            kResultOk
        } else {
            kResultFalse
        }
    }
    unsafe fn attached(&self, parent: *mut c_void, kind: FIDString) -> tresult {
        if !is_main_thread() || parent.is_null() || self.isPlatformTypeSupported(kind) != kResultOk
        {
            return kInvalidArgument;
        }
        self.unmount();
        self.state.query_port();
        let opts = WindowOptions {
            window_bounds: Some(bounds(self.frame.height.get())),
            show: false,
            focus: false,
            ..Default::default()
        };
        let mounted = GPUI.with(|app| {
            app.update(|cx| {
                let handle = cx
                    .open_embedded_window(opts, parent, |window, cx| {
                        if let Some(view) = native_view(window) {
                            // VST3 onSize owns the child size while the host resizes its container.
                            let _: () = msg_send![view, setAutoresizingMask: 0usize];
                        }
                        cx.new(|cx| {
                            Editor::new(self.state.clone(), window, cx, {
                                let frame = self.frame.clone();
                                move |height, _, cx| {
                                    let pending = (height != frame.height.get()).then_some(height);
                                    let previous = frame.pending_height.replace(pending);
                                    if previous.is_some() || pending.is_none() {
                                        return;
                                    }
                                    let frame = frame.clone();
                                    // A host may call onSize synchronously from resizeView.
                                    cx.foreground_executor()
                                        .spawn(async move {
                                            let Some(height) = frame.pending_height.take() else {
                                                return;
                                            };
                                            let view = frame.view.get();
                                            if !view.is_null() && height != frame.height.get() {
                                                unsafe {
                                                    if let Some(host) =
                                                        ComRef::from_raw(frame.frame.get())
                                                    {
                                                        host.resizeView(view, &mut rect(height));
                                                    }
                                                }
                                            }
                                        })
                                        .detach();
                                }
                            })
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
        let Some(out) = out.as_mut() else {
            return kInvalidArgument;
        };
        *out = rect(self.frame.height.get());
        kResultOk
    }
    unsafe fn onSize(&self, new: *mut ViewRect) -> tresult {
        let Some(new) = new.as_ref() else {
            return kInvalidArgument;
        };
        let height = new.bottom.saturating_sub(new.top).clamp(HEIGHT, 800);
        self.frame.height.set(height);
        let view = self.mounted.borrow_mut().as_mut().and_then(|m| {
            m.window
                .update(&mut m.app, |_, window, _| native_view(window))
                .ok()
                .flatten()
        });
        if let Some(view) = view {
            let _: () =
                msg_send![view, setFrameSize: NSSize::new(f64::from(WIDTH), f64::from(height))];
        }
        kResultOk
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
                let window: id = msg_send![view, window];
                if window != nil {
                    let _: objc::runtime::BOOL = msg_send![window, makeFirstResponder: view];
                }
            }
        }
        kResultOk
    }
    unsafe fn setFrame(&self, frame: *mut IPlugFrame) -> tresult {
        self.frame.frame.set(frame);
        kResultOk
    }
    unsafe fn canResize(&self) -> tresult {
        kResultOk
    }
    unsafe fn checkSizeConstraint(&self, out: *mut ViewRect) -> tresult {
        let Some(out) = out.as_mut() else {
            return kInvalidArgument;
        };
        *out = rect(out.bottom.saturating_sub(out.top).clamp(HEIGHT, 800));
        kResultOk
    }
}

#[doc(hidden)]
pub fn smoke() {
    use objc::class;

    struct HostFrame {
        height: Cell<i32>,
        requests: Cell<usize>,
        parent: id,
    }
    impl Class for HostFrame {
        type Interfaces = (IPlugFrame,);
    }
    impl IPlugFrameTrait for HostFrame {
        unsafe fn resizeView(&self, view: *mut IPlugView, size: *mut ViewRect) -> tresult {
            self.requests.set(self.requests.get() + 1);
            let view = ComRef::from_raw(view).unwrap();
            let mut previous = rect(0);
            assert_eq!(view.getSize(&mut previous), kResultOk);
            let children: id = msg_send![self.parent, subviews];
            let child: id = msg_send![children, objectAtIndex: 0usize];
            let _: () = msg_send![self.parent, setFrameSize: NSSize::new(f64::from(WIDTH), f64::from((*size).bottom))];
            let frame: NSRect = msg_send![child, frame];
            assert_eq!(frame.size.height, f64::from(previous.bottom));
            self.height.set((*size).bottom);
            assert_eq!(view.onSize(size), kResultOk);
            let frame: NSRect = msg_send![child, frame];
            assert_eq!(frame.size.height, f64::from((*size).bottom));
            kResultOk
        }
    }

    unsafe fn run_events() {
        let date: id = msg_send![class!(NSDate), dateWithTimeIntervalSinceNow: 0.08f64];
        let run_loop: id = msg_send![class!(NSRunLoop), currentRunLoop];
        let _: () = msg_send![run_loop, runUntilDate: date];
    }

    unsafe fn click(window: id, child: id, x: f64, y: f64) {
        let frame: NSRect = msg_send![child, frame];
        let position: NSPoint =
            msg_send![child, convertPoint: NSPoint::new(x, frame.size.height - y) toView: nil];
        let window_number: isize = msg_send![window, windowNumber];
        for (kind, selector) in [(1usize, sel!(mouseDown:)), (2, sel!(mouseUp:))] {
            let event: id = msg_send![class!(NSEvent),
                mouseEventWithType: kind location: position modifierFlags: 0usize timestamp: 0f64
                windowNumber: window_number context: nil eventNumber: 0isize clickCount: 1isize pressure: 1f32];
            let _: () = msg_send![child, performSelector: selector withObject: event];
        }
    }

    // Exercise the plugin editor in an AppKit run loop with a non-zero view offset.
    unsafe {
        let pool: id = msg_send![class!(NSAutoreleasePool), new];
        let app: id = msg_send![class!(NSApplication), sharedApplication];
        let _: () = msg_send![app, finishLaunching];
        let window: id = msg_send![class!(NSWindow), alloc];
        let window: id = msg_send![window, initWithContentRect: NSRect::new(NSPoint::new(100., 100.), NSSize::new(640., 680.))
            styleMask: 1usize backing: 2usize defer: objc::runtime::NO];
        let _: () = msg_send![window, setReleasedWhenClosed: objc::runtime::NO];
        let content: id = msg_send![window, contentView];
        let parent: id = msg_send![class!(NSView), alloc];
        let parent: id = msg_send![parent, initWithFrame: NSRect::new(NSPoint::new(25., 19.), NSSize::new(560., 640.))];
        let _: () = msg_send![content, addSubview: parent];
        let _: () = msg_send![window, makeKeyAndOrderFront: nil];
        let before: id = msg_send![app, delegate];
        let state = Arc::new(EditorState::default());
        let view = ComPtr::from_raw(create(state.clone())).unwrap();
        let host = ComWrapper::new(HostFrame {
            height: Cell::new(0),
            requests: Cell::new(0),
            parent,
        });
        let frame = host.to_com_ptr::<IPlugFrame>().unwrap();
        assert_eq!(view.setFrame(frame.as_ptr()), kResultOk);
        let mut size = rect(0);
        assert_eq!(view.getSize(&mut size), kResultOk);
        assert_eq!(size.bottom, HEIGHT);
        for _ in 0..2 {
            state.edit_sysex_mode(SysExMode::FixedSize);
            state.gates.lock().unwrap()[0].0[0] = -1;
            assert_eq!(view.attached(parent.cast(), c"NSView".as_ptr()), kResultOk);
            let views: id = msg_send![parent, subviews];
            let count: usize = msg_send![views, count];
            assert_eq!(count, 1);
            let child: id = msg_send![views, objectAtIndex: 0usize];
            let _: objc::runtime::BOOL = msg_send![window, makeFirstResponder: child];
            run_events();
            let opened = Instant::now();
            click(window, child, 93., 78.);
            run_events();
            assert_eq!(host.height.get(), HEIGHT + 48);
            assert!(
                opened.elapsed() < Duration::from_millis(350),
                "channel picker took {:?}",
                opened.elapsed()
            );
            let child_frame: NSRect = msg_send![child, frame];
            assert_eq!(child_frame.size.height, f64::from(HEIGHT + 48));
            click(window, child, 30., 341.);
            assert_eq!(state.gates.lock().unwrap()[0].0[0], 0);
            println!(
                "Channel picker opened and accepted input in {:?}",
                opened.elapsed()
            );
            click(window, child, 185., 78.);
            run_events();
            assert_eq!(host.height.get(), HEIGHT + 278);
            let resize_count = host.requests.get();
            click(window, child, 518., 24.);
            run_events();
            assert!(host.height.get() < HEIGHT + 278);
            assert_eq!(host.requests.get(), resize_count + 1);
            click(window, child, 136., 322.);
            assert_eq!(state.sysex_mode(), SysExMode::Efficient);
            click(window, child, 216., 322.);
            assert_eq!(state.sysex_mode(), SysExMode::FixedSize);
            run_events();
            assert_eq!(host.requests.get(), resize_count + 1);
            click(window, child, 518., 24.);
            run_events();
            assert_eq!(host.height.get(), HEIGHT);
            assert_eq!(host.requests.get(), resize_count + 2);
            click(window, child, 518., 24.);
            click(window, child, 518., 24.);
            run_events();
            assert_eq!(host.height.get(), HEIGHT);
            assert_eq!(host.requests.get(), resize_count + 2);
            assert_eq!(view.removed(), kResultOk);
            assert_eq!(view.onSize(&mut rect(HEIGHT)), kResultOk);
            let views: id = msg_send![parent, subviews];
            let count: usize = msg_send![views, count];
            assert_eq!(count, 0);
        }
        let after: id = msg_send![app, delegate];
        assert_eq!(before, after);
        assert_eq!(view.setFrame(ptr::null_mut()), kResultOk);
        let _: () = msg_send![window, orderOut: nil];
        let _: () = msg_send![parent, release];
        let _: () = msg_send![window, release];
        let _: () = msg_send![pool, drain];
    }
    println!("GPUI editor attached, resized, edited, detached, and reopened successfully");
}
