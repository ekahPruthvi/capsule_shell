use gtk4::{
    Application, ApplicationWindow, Box as GtkBox, Button, DrawingArea, Label, Orientation,
    Overlay, cairo, gdk, glib, pango, prelude::*,
};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

const TICK_MS: u32 = 16;
const SETTLE_STEPS: u32 = 6;
const FADE_IN_STEPS: u32 = 24;
const RISE_STEPS: u32 = 60;
const HINT_STEPS: u32 = 22;
const UNLOCK_STEPS: u32 = 24;

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    FadeIn,
    Rise,
    Hint,
    Idle,
    Unlocking,
}

struct LockPiece {
    window: ApplicationWindow,
    scrim: DrawingArea,
    glass: Button,
    pill: GtkBox,
    clock_row: GtkBox,
    column: GtkBox,
    time: Label,
    ampm: Label,
    hint: Label,
    start_top: i32,
    end_top: i32,
    small_font: f64,
    big_font: f64,
}

// Ratios taken from the time capsule: 10px ampm next to a 26px clock,
// 6px outer padding, 20px inner padding and 5px spacing.
const AMPM_RATIO: f64 = 10.0 / 26.0;
const OUTER_PAD_RATIO: f64 = 6.0 / 26.0;
const INNER_PAD_RATIO: f64 = 20.0 / 26.0;
const SPACING_RATIO: f64 = 5.0 / 26.0;

fn smoothstep(p: f64) -> f64 {
    let p = p.clamp(0.0, 1.0);
    p * p * (3.0 - 2.0 * p)
}

fn ease_out_cubic(p: f64) -> f64 {
    let p = p.clamp(0.0, 1.0) - 1.0;
    p * p * p + 1.0
}

/// `font` is the capsule clock size; padding and the ampm label scale with it
/// so the pill keeps the time capsule's proportions at any size.
fn scale_clock(piece: &LockPiece, font: f64) {
    set_font_size(&piece.time, font);
    set_font_size(&piece.ampm, (font * AMPM_RATIO).max(6.0));

    let outer = (font * OUTER_PAD_RATIO).round() as i32;
    let inner = (font * INNER_PAD_RATIO).round() as i32;

    piece.pill.set_margin_top(outer);
    piece.pill.set_margin_bottom(outer);
    piece.pill.set_margin_start(outer);
    piece.pill.set_margin_end(outer);
    piece.time.set_margin_start(inner);
    piece.ampm.set_margin_end(inner);
    piece
        .clock_row
        .set_spacing((font * SPACING_RATIO).round() as i32);
}

fn set_font_size(label: &Label, px: f64) {
    // AttrSize is in points, everything else here is in CSS pixels.
    let points = px * 72.0 / 96.0;
    let attrs = pango::AttrList::new();
    attrs.insert(pango::AttrSize::new(
        (points * pango::SCALE as f64).round() as i32
    ));
    label.set_attributes(Some(&attrs));
}

fn clock_texts() -> (String, String) {
    let now = chrono::Local::now();
    (
        now.format("%I:%M").to_string(),
        now.format(" %p \n %a, %b %e").to_string(),
    )
}

fn paint_black(scrim: &DrawingArea) {
    scrim.set_draw_func(|_, cr: &cairo::Context, _, _| {
        cr.set_source_rgb(0.0, 0.0, 0.0);
        let _ = cr.paint();
    });
}

fn build_piece(
    app: &Application,
    monitor: &gdk::Monitor,
    trigger_unlock: &Rc<dyn Fn()>,
) -> LockPiece {
    let geometry = monitor.geometry();
    let height = geometry.height().max(480) as f64;

    // 26px is the time capsule's clock size; it grows from there.
    let small_font = 26.0;
    let big_font = (height / 9.0).clamp(56.0, 132.0);

    let window = ApplicationWindow::builder()
        .application(app)
        .title("capsuleLock")
        .build();

    window.init_layer_shell();
    window.set_namespace(Some("Lockscreen"));
    window.set_layer(Layer::Overlay);
    window.set_monitor(Some(monitor));
    window.set_exclusive_zone(-1);
    window.set_keyboard_mode(KeyboardMode::Exclusive);
    window.set_anchor(Edge::Top, true);
    window.set_anchor(Edge::Bottom, true);
    window.set_anchor(Edge::Left, true);
    window.set_anchor(Edge::Right, true);
    window.remove_css_class("background");

    let scrim = DrawingArea::new();
    scrim.set_hexpand(true);
    scrim.set_vexpand(true);
    scrim.set_opacity(0.0);
    paint_black(&scrim);

    let (time_text, ampm_text) = clock_texts();

    // Same widgets and classes as the time capsule clock.
    let time = Label::new(Some(&time_text));
    time.set_css_classes(&["lockClockTime"]);

    let ampm = Label::new(Some(&ampm_text));
    ampm.set_css_classes(&["lockAmpm"]);

    let clock_row = GtkBox::new(Orientation::Horizontal, 5);
    clock_row.set_halign(gtk4::Align::Center);
    clock_row.append(&time);
    clock_row.append(&ampm);

    let pill = GtkBox::new(Orientation::Vertical, 0);
    pill.set_css_classes(&["lockPill"]);
    pill.append(&clock_row);

    let glass = Button::builder()
        .css_classes(["lockCapsule"])
        .child(&pill)
        .build();
    glass.set_focusable(true);
    glass.set_opacity(0.0);

    let hint = Label::new(Some("Press Enter to unlock"));
    hint.set_css_classes(&["lockHint"]);
    hint.set_halign(gtk4::Align::Center);
    hint.set_opacity(0.0);

    let column = GtkBox::new(Orientation::Vertical, 18);
    column.set_halign(gtk4::Align::Center);
    column.set_valign(gtk4::Align::Start);
    column.append(&glass);
    column.append(&hint);

    let start_top = 11;
    let end_top = (height * 0.09).round().clamp(36.0, 110.0) as i32;
    column.set_margin_top(start_top);

    let overlay = Overlay::new();
    overlay.set_child(Some(&scrim));
    overlay.add_overlay(&column);
    window.set_child(Some(&overlay));

    glass.connect_clicked({
        let trigger = trigger_unlock.clone();
        move |_| trigger()
    });

    let keys = gtk4::EventControllerKey::new();
    keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
    keys.connect_key_pressed({
        let trigger = trigger_unlock.clone();
        move |_, key, _, _| {
            if matches!(
                key,
                gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter
            ) {
                trigger();
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        }
    });
    window.add_controller(keys);

    let piece = LockPiece {
        window,
        scrim,
        glass,
        pill,
        clock_row,
        column,
        time,
        ampm,
        hint,
        start_top,
        end_top,
        small_font,
        big_font,
    };
    scale_clock(&piece, small_font);

    piece.window.present();
    piece.glass.grab_focus();

    piece
}

fn load_theme_css() {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    let css_path = format!("{}/.config/capsule/dark.css", home);
    let css = gtk4::CssProvider::new();
    css.load_from_file(&gtk4::gio::File::for_path(&css_path));
    if let Some(display) = gdk::Display::default() {
        gtk4::style_context_add_provider_for_display(
            &display,
            &css,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

fn spawn_lockscreen(app: &Application) {
    static SPAWNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if SPAWNED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        // A second launch just remotely activated the locks that is already up.
        return;
    }
    load_theme_css();

    let Some(display) = gdk::Display::default() else {
        app.quit();
        return;
    };

    let unlocking = Rc::new(Cell::new(false));
    let phase = Rc::new(Cell::new(Phase::FadeIn));
    let step = Rc::new(Cell::new(0u32));

    let trigger_unlock: Rc<dyn Fn()> = {
        let phase = phase.clone();
        let step = step.clone();
        let unlocking = unlocking.clone();
        Rc::new(move || {
            if unlocking.replace(true) {
                return;
            }
            step.set(0);
            phase.set(Phase::Unlocking);
        })
    };

    let monitors = display.monitors();
    let pieces: Rc<RefCell<Vec<LockPiece>>> = Rc::new(RefCell::new(Vec::new()));

    for i in 0..monitors.n_items() {
        let Some(monitor) = monitors.item(i).and_downcast::<gdk::Monitor>() else {
            continue;
        };
        pieces
            .borrow_mut()
            .push(build_piece(app, &monitor, &trigger_unlock));
    }

    if pieces.borrow().is_empty() {
        app.quit();
        return;
    }

    let clock_labels: Vec<(Label, Label)> = pieces
        .borrow()
        .iter()
        .map(|p| (p.time.clone(), p.ampm.clone()))
        .collect();
    glib::timeout_add_seconds_local(5, move || {
        let (time_text, date_text) = clock_texts();
        for (time, date) in &clock_labels {
            if time.text() != time_text {
                time.set_text(&time_text);
                date.set_text(&date_text);
            }
        }
        glib::ControlFlow::Continue
    });

    let pieces_driver = pieces.clone();
    let app = app.clone();
    glib::timeout_add_local(Duration::from_millis(TICK_MS as u64), move || {
        let pieces = pieces_driver.borrow();
        match phase.get() {
            Phase::FadeIn => {
                let s = step.get() + 1;
                step.set(s);
                // Let the surfaces be mapped before the first visible frame.
                let raw = if s <= SETTLE_STEPS {
                    0.0
                } else {
                    (s - SETTLE_STEPS) as f64 / FADE_IN_STEPS as f64
                };
                let p = smoothstep(raw);
                let clock_p = smoothstep((p * 1.35).min(1.0));
                for piece in pieces.iter() {
                    piece.scrim.set_opacity(p);
                    piece.glass.set_opacity(clock_p);
                }
                if s >= FADE_IN_STEPS + SETTLE_STEPS {
                    for piece in pieces.iter() {
                        piece.glass.add_css_class("lockJiggle");
                    }
                    step.set(0);
                    phase.set(Phase::Rise);
                }
            }
            Phase::Rise => {
                let s = step.get() + 1;
                step.set(s);
                let raw = (s as f64 / RISE_STEPS as f64).min(1.0);
                let eased = ease_out_cubic(raw);
                for piece in pieces.iter() {
                    let top =
                        piece.start_top as f64 + (piece.end_top - piece.start_top) as f64 * eased;
                    piece.column.set_margin_top(top.round() as i32);
                    let font = piece.small_font + (piece.big_font - piece.small_font) * eased;
                    scale_clock(piece, font);
                }
                if s >= RISE_STEPS {
                    for piece in pieces.iter() {
                        piece.glass.remove_css_class("lockJiggle");
                    }
                    step.set(0);
                    phase.set(Phase::Hint);
                }
            }
            Phase::Hint => {
                let s = step.get() + 1;
                step.set(s);
                let p = smoothstep(s as f64 / HINT_STEPS as f64);
                for piece in pieces.iter() {
                    piece.hint.set_opacity(p);
                }
                if s >= HINT_STEPS {
                    phase.set(Phase::Idle);
                }
            }
            Phase::Idle => {}
            Phase::Unlocking => {
                let s = step.get() + 1;
                step.set(s);
                let p = smoothstep(s as f64 / UNLOCK_STEPS as f64);
                let left = 1.0 - p;
                for piece in pieces.iter() {
                    piece.scrim.set_opacity(left);
                    piece.glass.set_opacity(left);
                    piece.hint.set_opacity(left);
                    let top = piece.end_top as f64 + (piece.start_top - piece.end_top) as f64 * p;
                    piece.column.set_margin_top(top.round() as i32);
                    let font = piece.big_font + (piece.small_font - piece.big_font) * p;
                    scale_clock(piece, font);
                }
                if s >= UNLOCK_STEPS {
                    for piece in pieces.iter() {
                        piece.window.close();
                    }
                    app.quit();
                    return glib::ControlFlow::Break;
                }
            }
        }
        glib::ControlFlow::Continue
    });
}

pub fn run() -> i32 {
    let app = Application::new(Some("ekah.scu.cynideshell.lock"), Default::default());
    app.connect_activate(spawn_lockscreen);
    // Do not let GTK parse the parent's argv (it rejects anything it does not know).
    app.run_with_args(&["capsule"]);
    0
}
