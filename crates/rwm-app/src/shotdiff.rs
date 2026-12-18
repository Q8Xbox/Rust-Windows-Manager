//! Developer tool: compare two runs of the screenshot renderer, so a layout that moved, a text
//! that overflows or a control that disappeared shows up without looking at every picture.
//!
//! `rwm --shots-diff <base> <new> <out>` compares every PNG in <new> (and its folders, such as
//! ar and en) with the file of the same name in <base>. It writes, in <out>, a picture of each
//! changed screen with the changed areas in red, and report.html, most changed first. Exit
//! code 0 when nothing changed, 1 when something did, 2 on an error.
//!
//! Some screens show live data (processes, connections, times); names listed in <base>/live.txt,
//! one per line, are reported apart, so their changes don't hide the others.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// A channel difference below this is anti-aliasing, not a change.
const TOLERANCE: u8 = 24;
/// The grid the changes are counted in, in pixels.
const BLOCK: usize = 16;
/// Changed pixels for a block to count as changed.
const BLOCK_MIN: usize = 4;

struct Image {
    w: usize,
    h: usize,
    rgba: Vec<u8>,
}

fn read(path: &Path) -> Result<Image, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
    decoder.set_transformations(png::Transformations::EXPAND);
    let mut reader = decoder.read_info().map_err(|e| format!("{}: {e}", path.display()))?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).map_err(|e| format!("{}: {e}", path.display()))?;
    let (w, h) = (info.width as usize, info.height as usize);
    let rgba = match info.color_type {
        png::ColorType::Rgba => buf[..w * h * 4].to_vec(),
        png::ColorType::Rgb => buf[..w * h * 3].chunks(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        other => return Err(format!("{}: unexpected colour type {other:?}", path.display())),
    };
    Ok(Image { w, h, rgba })
}

fn write(path: &Path, img: &Image) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), img.w as u32, img.h as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .and_then(|mut w| w.write_image_data(&img.rgba))
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Which blocks changed, row by row; None when the sizes differ.
fn changed_blocks(a: &Image, b: &Image) -> Option<Vec<bool>> {
    if a.w != b.w || a.h != b.h {
        return None;
    }
    let (bw, bh) = (a.w.div_ceil(BLOCK), a.h.div_ceil(BLOCK));
    let mut counts = vec![0usize; bw * bh];
    for y in 0..a.h {
        for x in 0..a.w {
            let i = (y * a.w + x) * 4;
            let differs = (0..3).any(|c| a.rgba[i + c].abs_diff(b.rgba[i + c]) > TOLERANCE);
            if differs {
                counts[(y / BLOCK) * bw + x / BLOCK] += 1;
            }
        }
    }
    Some(counts.into_iter().map(|n| n >= BLOCK_MIN).collect())
}

/// The new picture, faded, with the changed blocks in red.
fn overlay(new: &Image, blocks: &[bool]) -> Image {
    let bw = new.w.div_ceil(BLOCK);
    let mut out = Vec::with_capacity(new.rgba.len());
    for y in 0..new.h {
        for x in 0..new.w {
            let i = (y * new.w + x) * 4;
            let p = &new.rgba[i..i + 4];
            if blocks[(y / BLOCK) * bw + x / BLOCK] {
                out.extend([(p[0] as u16 / 3 + 170) as u8, p[1] / 3, p[2] / 3, 255]);
            } else {
                let grey = ((p[0] as u16 + p[1] as u16 + p[2] as u16) / 3) as u8;
                out.extend([grey / 2 + 100, grey / 2 + 100, grey / 2 + 100, 255]);
            }
        }
    }
    Image { w: new.w, h: new.h, rgba: out }
}

/// Every PNG under `dir`, as paths relative to it ("en/01-home-light.png").
fn pictures(dir: &Path) -> Vec<PathBuf> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(root, &p, out);
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("png"))
                && let Ok(rel) = p.strip_prefix(root)
            {
                out.push(rel.to_path_buf());
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

struct Row {
    name: String,
    /// share of the picture that changed, 0–1; 1 for a new, removed or resized picture
    share: f32,
    note: &'static str,
    live: bool,
    diff: Option<String>,
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn url(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    format!("file:///{}", s.trim_start_matches('/')).replace(' ', "%20")
}

pub fn run(args: &[String]) -> ExitCode {
    let [base, new, out] = args else {
        eprintln!("usage: rwm --shots-diff <base folder> <new folder> <report folder>");
        return ExitCode::from(2);
    };
    match compare(Path::new(base), Path::new(new), Path::new(out)) {
        Ok(changed) => {
            if changed { ExitCode::from(1) } else { ExitCode::SUCCESS }
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
    }
}

fn compare(base: &Path, new: &Path, out: &Path) -> Result<bool, String> {
    if !new.is_dir() {
        return Err(format!("{} is not a folder", new.display()));
    }
    let _ = std::fs::remove_dir_all(out);
    std::fs::create_dir_all(out).map_err(|e| e.to_string())?;
    let live: Vec<String> = std::fs::read_to_string(base.join("live.txt"))
        .unwrap_or_default()
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    let is_live = |name: &str| {
        let file = name.rsplit(['/', '\\']).next().unwrap_or(name);
        live.iter().any(|l| file.trim_end_matches(".png") == l.trim_end_matches(".png"))
    };
    let (old, now) = (pictures(base), pictures(new));
    let mut rows = Vec::new();
    for rel in &now {
        let name = rel.to_string_lossy().replace('\\', "/");
        if !old.contains(rel) {
            rows.push(Row { name: name.clone(), share: 1.0, note: "new", live: is_live(&name), diff: None });
            continue;
        }
        let (a, b) = (read(&base.join(rel))?, read(&new.join(rel))?);
        let Some(blocks) = changed_blocks(&a, &b) else {
            rows.push(Row { name: name.clone(), share: 1.0, note: "size changed", live: is_live(&name), diff: None });
            continue;
        };
        let share = blocks.iter().filter(|&&c| c).count() as f32 / blocks.len().max(1) as f32;
        let diff = if share > 0.0 {
            let file = name.replace('/', "-");
            write(&out.join(&file), &overlay(&b, &blocks))?;
            Some(file)
        } else {
            None
        };
        rows.push(Row { name: name.clone(), share, note: "", live: is_live(&name), diff });
    }
    for rel in old.iter().filter(|r| !now.contains(r)) {
        let name = rel.to_string_lossy().replace('\\', "/");
        rows.push(Row { name: name.clone(), share: 1.0, note: "removed", live: is_live(&name), diff: None });
    }
    rows.sort_by(|a, b| a.live.cmp(&b.live).then(b.share.total_cmp(&a.share)).then(a.name.cmp(&b.name)));

    let changed: Vec<&Row> = rows.iter().filter(|r| r.share > 0.0 && !r.live).collect();
    let live_changed = rows.iter().filter(|r| r.share > 0.0 && r.live).count();
    let mut html = String::from(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>Screenshot changes</title><style>\
         body{font:14px 'Segoe UI',sans-serif;margin:24px;background:#f3f3f3;color:#1a1a1a}\
         h1{font-size:20px}h2{font-size:16px;margin-top:32px}\
         .row{background:#fff;border:1px solid #e5e5e5;border-radius:8px;padding:12px;margin:12px 0}\
         .pics{display:flex;gap:8px}.pics figure{margin:0;flex:1}.pics img{width:100%;border:1px solid #ddd}\
         figcaption{font-size:12px;color:#5d5d5d}.share{font-weight:600}\
         </style></head><body>",
    );
    html.push_str(&format!(
        "<h1>{} of {} screens changed</h1><p>Red: areas that differ from the base. Screens with live data changed: {}.</p>",
        changed.len(),
        rows.len(),
        live_changed
    ));
    for (title, live) in [("Changed", false), ("Live data (expected to change)", true)] {
        let list: Vec<&Row> = rows.iter().filter(|r| r.share > 0.0 && r.live == live).collect();
        if list.is_empty() {
            continue;
        }
        html.push_str(&format!("<h2>{title}</h2>"));
        for r in list {
            html.push_str(&format!(
                "<div class=\"row\"><div><span class=\"share\">{:.1}%</span> {} {}</div><div class=\"pics\">",
                r.share * 100.0,
                html_escape(&r.name),
                r.note
            ));
            for (cap, p) in [("base", base.join(&r.name)), ("new", new.join(&r.name))] {
                if p.is_file() {
                    html.push_str(&format!("<figure><img src=\"{}\"><figcaption>{cap}</figcaption></figure>", html_escape(&url(&p))));
                }
            }
            if let Some(d) = &r.diff {
                html.push_str(&format!("<figure><img src=\"{}\"><figcaption>changes</figcaption></figure>", html_escape(d)));
            }
            html.push_str("</div></div>");
        }
    }
    html.push_str("</body></html>");
    std::fs::write(out.join("report.html"), html).map_err(|e| e.to_string())?;

    for r in &changed {
        println!("{:>6.1}%  {} {}", r.share * 100.0, r.name, r.note);
    }
    println!(
        "{} of {} screens changed ({} more with live data); report: {}",
        changed.len(),
        rows.len(),
        live_changed,
        out.join("report.html").display()
    );
    Ok(!changed.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: usize, h: usize, v: u8) -> Image {
        Image { w, h, rgba: [v, v, v, 255].repeat(w * h) }
    }

    #[test]
    fn counts_changed_blocks_and_ignores_anti_aliasing() {
        let a = solid(64, 32, 100);
        let mut b = solid(64, 32, 100 + TOLERANCE);
        assert!(changed_blocks(&a, &b).unwrap().iter().all(|c| !c), "a small shade difference is not a change");
        // a 5×5 square inside the second block of the first row
        for y in 2..7 {
            for x in 20..25 {
                b.rgba[(y * 64 + x) * 4] = 255;
            }
        }
        let blocks = changed_blocks(&a, &b).unwrap();
        assert_eq!(blocks.iter().filter(|&&c| c).count(), 1);
        assert!(blocks[1]);
        assert!(changed_blocks(&a, &solid(32, 32, 100)).is_none());
    }

    #[test]
    fn reports_changed_new_and_removed_screens() {
        let root = std::env::temp_dir().join(format!("rwm-shotdiff-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (base, new, out) = (root.join("base"), root.join("new"), root.join("out"));
        for d in [&base, &new] {
            std::fs::create_dir_all(d.join("en")).unwrap();
        }
        write(&base.join("en/same.png"), &solid(32, 32, 50)).unwrap();
        write(&new.join("en/same.png"), &solid(32, 32, 50)).unwrap();
        write(&base.join("en/moved.png"), &solid(32, 32, 50)).unwrap();
        write(&new.join("en/moved.png"), &solid(32, 32, 200)).unwrap();
        write(&base.join("en/gone.png"), &solid(32, 32, 50)).unwrap();
        write(&new.join("en/added.png"), &solid(32, 32, 50)).unwrap();
        write(&base.join("en/clock.png"), &solid(32, 32, 50)).unwrap();
        write(&new.join("en/clock.png"), &solid(32, 32, 90)).unwrap();
        std::fs::write(base.join("live.txt"), "# live data\nclock\n").unwrap();
        assert!(compare(&base, &new, &out).unwrap());
        let html = std::fs::read_to_string(out.join("report.html")).unwrap();
        assert!(html.contains("<h1>3 of 5 screens changed</h1>"), "{html}");
        assert!(html.contains("en/moved.png") && html.contains("added.png") && html.contains("removed"));
        assert!(out.join("en-moved.png").is_file() && !out.join("en-same.png").exists());
        // nothing changed: exit code 0
        assert!(!compare(&new, &new, &out).unwrap());
        let _ = std::fs::remove_dir_all(&root);
    }
}
