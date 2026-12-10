use gtk4::{
    cairo, gdk, glib, pango, prelude::*, Application, ApplicationWindow, Box as GtkBox, Button,
    DrawingArea, Label, Orientation, Overlay,
};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

const TICK_MS: u32 = 16;
const FADE_IN_STEPS: u32 = 22;
const RISE_STEPS: u32 = 48;
const HINT_STEPS: u32 = 18;
const UNLOCK_STEPS: u32 = 22;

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
    column: GtkBox,
    time: Label,
    date: Label,
    hint: Label,
    start_top: i32,
    end_top: i32,
    small_font: f64,
    big_font: f64,
}

fn smoothstep(p: f64) -> f64 {
    let p = p.clamp(0.0, 1.0);
    p * p * (3.0 - 2.0 * p)
}

fn ease_out_back(p: f64) -> f64 {
    const C1: f64 = 1.70158;
    const C3: f64 = C1 + 1.0;
    let p = p.clamp(0.0, 1.0) - 1.0;
    1.0 + C3 * p * p * p + C1 * p * p
}

fn set_font_size(label: &Label, px: f64) {
    let attrs = pango::AttrList::new();
    attrs.insert(pango::AttrSize::new(
        (px * pango::SCALE as f64).round() as i32,
    ));
    label.set_attributes(Some(&attrs));
}

fn clock_texts() -> (String, String) {
    let now = chrono::Local::now();
    (
        now.format("%I:%M").to_string(),
        now.format("%A, %B %e").to_string(),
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

    let small_font = (height / 30.0).clamp(28.0, 44.0);
    let big_font = (height / 9.0).clamp(56.0, 132.0);

    let window = ApplicationWindow::builder()
        .application(app)
        .title("capsuleLock")
        .css_classes(["lockWindow"])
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

    let (time_text, date_text) = clock_texts();

    let time = Label::new(Some(&time_text));
    time.set_css_classes(&["lockClockTime"]);
    time.set_halign(gtk4::Align::Center);
    set_font_size(&time, small_font);

    let date = Label::new(Some(&date_text));
    date.set_css_classes(&["lockClockDate"]);
    date.set_halign(gtk4::Align::Center);

    let clock_stack = GtkBox::new(Orientation::Vertical, 2);
    clock_stack.set_halign(gtk4::Align::Center);
    clock_stack.append(&time);
    clock_stack.append(&date);

    let glass = Button::builder()
        .css_classes(["lockGlass"])
        .child(&clock_stack)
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

    let start_top = (height * 0.40).round() as i32;
    let end_top = (height * 0.07).round().clamp(30.0, 120.0) as i32;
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

    window.present();
    glass.grab_focus();

    LockPiece {
        window,
        scrim,
        glass,
        column,
        time,
        date,
        hint,
        start_top,
        end_top,
        small_font,
        big_font,
    }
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
        .map(|p| (p.time.clone(), p.date.clone()))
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
                let p = smoothstep(s as f64 / FADE_IN_STEPS as f64);
                for piece in pieces.iter() {
                    piece.scrim.set_opacity(p);
                    piece.glass.set_opacity(p);
                }
                if s >= FADE_IN_STEPS {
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
                let travel = ease_out_back(raw);
                let grow = smoothstep(raw);
                for piece in pieces.iter() {
                    let top = piece.start_top as f64
                        + (piece.end_top - piece.start_top) as f64 * travel;
                    piece.column.set_margin_top(top.round() as i32);
                    set_font_size(
                        &piece.time,
                        piece.small_font + (piece.big_font - piece.small_font) * grow,
                    );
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
                    piece
                        .column
                        .set_margin_top(piece.end_top - (40.0 * p).round() as i32);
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
