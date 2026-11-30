//! Render test mode (like `pill_render_states` in pill.rs): every step as a PNG, placed exactly
//! like the window in the mockup screenshots (`_dev/mockups/installer-2026-11/shots/a-*.png`,
//! 1470 x 960 at 150 %, window at 285, 128) so the two can be compared image by image.
//!
//!   cargo test render_states -- --ignored --nocapture
//!
//! Output: %TEMP%\spechy-setup-render\a-*.png (plus the same at 100 % and 200 % as *-1x / *-2x).
use super::canvas::{hex, Canvas};
use super::host::shadow_canvas;
use super::view::{App, Step};
use crate::install::{Choices, Failure};
use crate::options::Diagnosis;
use crate::progress::Stage;

fn write_png(path: &std::path::Path, c: &Canvas) {
    let mut rgba = Vec::with_capacity(c.px.len());
    for p in c.px.chunks_exact(4) {
        rgba.extend_from_slice(&[p[2], p[1], p[0], 255]);
    }
    let file = std::fs::File::create(path).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), c.w as u32, c.h as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(&rgba).unwrap();
}

/// Window plus shadow over the mockup's stage grey.
fn stage(win: &Canvas, scale: f32, fx: (f32, f32)) -> Canvas {
    let (sw, sh) = ((980.0 * scale).round() as i32, (640.0 * scale).round() as i32);
    let mut out = Canvas::new(sw, sh);
    out.fill(hex(0x1d1e21));
    let wx = (190.0 * scale).round() as i32;
    let wy = (85.333 * scale).round() as i32 + (fx.1 * scale).round() as i32;
    let shadow = shadow_canvas(scale);
    let m = (40.0 * scale).round() as i32;
    let opacity = fx.0;
    for (src, ox, oy) in [(&shadow, wx - m, wy - m), (win, wx, wy)] {
        for y in 0..src.h {
            for x in 0..src.w {
                let (dx, dy) = (ox + x, oy + y);
                if dx < 0 || dy < 0 || dx >= sw || dy >= sh {
                    continue;
                }
                let si = ((y * src.w + x) * 4) as usize;
                let di = ((dy * sw + dx) * 4) as usize;
                let a = src.px[si + 3] as f32 / 255.0 * opacity;
                for c in 0..3 {
                    out.px[di + c] = (src.px[si + c] as f32 * opacity + out.px[di + c] as f32 * (1.0 - a)).round().min(255.0) as u8;
                }
            }
        }
    }
    out
}

fn app(step: Step, reduced: bool) -> App {
    App::new(step, "0.1.19", reduced, Choices { autostart: true, desktop: true }, "%LOCALAPPDATA%\\Spechy".into(), 9)
}

fn run_to(a: &mut App, until: f64) {
    let mut t = a.now;
    while t < until {
        t += 1.0 / 30.0;
        a.tick(t);
        // the view records hit areas and settles hover state while drawing
        let mut c = Canvas::new(1, 1);
        a.render(&mut c, 1.0);
    }
}

#[test]
#[ignore = "writes PNGs to %TEMP%\\spechy-setup-render; run explicitly"]
fn render_states() {
    let out = std::env::temp_dir().join("spechy-setup-render");
    std::fs::create_dir_all(&out).unwrap();
    let error = Failure {
        code: 2,
        diagnosis: Diagnosis {
            headline: "Access denied".into(),
            subject: r"AppData\Local\Spechy\spechy.exe".into(),
            hint: "Is Spechy still running from this folder?".into(),
        },
    };
    type Setup = Box<dyn Fn(&mut App)>;
    let cases: Vec<(&str, Step, bool, Setup)> = vec![
        ("welcome", Step::Welcome, false, Box::new(|_| {})),
        ("welcome-rm", Step::Welcome, true, Box::new(|_| {})),
        ("options", Step::Options, false, Box::new(|_| {})),
        ("options-hover", Step::Options, false, Box::new(|a| {
            a.activate(super::paint::Id::Desktop);
        })),
        ("welcome-hover-close", Step::Welcome, false, Box::new(|_| {})),
        ("installing", Step::Installing, false, Box::new(|a| a.force_progress(0.62, Stage::Copying, None))),
        ("installing-rm", Step::Installing, true, Box::new(|a| a.force_progress(0.40, Stage::Unpacking, None))),
        ("done", Step::Done, false, Box::new(|_| {})),
        ("error", Step::Error, false, {
            let e = error.clone();
            Box::new(move |a| a.force_progress(0.57, Stage::Copying, Some(e.clone())))
        }),
        ("update", Step::Update, false, Box::new(|a| a.force_progress(0.46, Stage::Unpacking, None))),
        ("update-finish", Step::Update, false, Box::new(|a| a.force_progress(0.9, Stage::Finishing, None))),
    ];
    for (name, step, reduced, setup) in cases {
        for (scale, suffix) in [(1.5f32, ""), (1.0, "-1x"), (2.0, "-2x")] {
            let mut a = app(step, reduced);
            setup(&mut a);
            run_to(&mut a, 2.4);
            let hover = match name {
                "options-hover" => Some((300.0, 245.0)),
                "welcome-hover-close" => Some((577.0, 20.0)),
                _ => None,
            };
            if hover.is_some() {
                a.mouse_move(hover);
                run_to(&mut a, 2.8);
            }
            if name == "update-finish" {
                // after the heading swap, before the window fades
                a.force_update_finish();
                run_to(&mut a, 3.4);
            }
            let mut win = Canvas::new(1, 1);
            let started = std::time::Instant::now();
            a.render(&mut win, scale);
            let ms = started.elapsed().as_secs_f64() * 1000.0;
            write_png(&out.join(format!("a-{name}{suffix}.png")), &stage(&win, scale, a.window_fx()));
            if suffix.is_empty() {
                println!("{name}: frame {ms:.2} ms");
            }
        }
    }
    println!("written to {}", out.display());
}

#[test]
#[ignore = "timing; run explicitly in release"]
fn frame_cost() {
    for step in [Step::Welcome, Step::Options, Step::Installing, Step::Done, Step::Error, Step::Update] {
        let mut a = app(step, false);
        if step == Step::Error {
            a.force_progress(0.5, Stage::Copying, None);
        }
        run_to(&mut a, 2.0);
        let mut c = Canvas::new(1, 1);
        a.render(&mut c, 1.5);
        let n = 60;
        let started = std::time::Instant::now();
        for i in 0..n {
            a.tick(2.0 + i as f64 / 30.0);
            a.render(&mut c, 1.5);
        }
        println!("{step:?} frame at 150 %: {:.2} ms", started.elapsed().as_secs_f64() * 1000.0 / n as f64);
    }
}

#[test]
#[ignore = "timing; run explicitly in release"]
fn part_cost() {
    let mut c = Canvas::new(900, 600);
    c.fill(hex(0x0e0e0e));
    let t = std::time::Instant::now();
    for _ in 0..60 { c.blur_region(54, 194, 846, 470, 15.0, (hex(0x131313), 0.72), |_, _| 1.0); }
    println!("blur {:.2} ms", t.elapsed().as_secs_f64() * 1000.0 / 60.0);
    let t = std::time::Instant::now();
    for _ in 0..60 { c.rrect(54.0, 194.0, 792.0, 276.0, 21.0, hex(0x131313), 0.5); }
    println!("rrect {:.2} ms", t.elapsed().as_secs_f64() * 1000.0 / 60.0);
    let t = std::time::Instant::now();
    for _ in 0..60 { c.rrect_stroke(53.0, 193.0, 794.0, 278.0, 22.0, 1.5, hex(0xede8dd), 0.08); }
    println!("stroke {:.2} ms", t.elapsed().as_secs_f64() * 1000.0 / 60.0);
    let t = std::time::Instant::now();
    for _ in 0..60 { c.cut_rrect(0.0, 0.0, 900.0, 600.0, 18.0); }
    println!("cut {:.2} ms", t.elapsed().as_secs_f64() * 1000.0 / 60.0);
    let mut f = super::field::Field::new(false);
    let t = std::time::Instant::now();
    for _ in 0..60 { f.draw(&mut c, 1.5, 0, 0, 600.0, 400.0); }
    println!("field {:.2} ms", t.elapsed().as_secs_f64() * 1000.0 / 60.0);
}
