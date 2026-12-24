//! Draws what the display would show, as text. One block per page, in the hub's order.

use hub_core::{short_duration, Freshness};
use hub_protocol::layout::{self, Align, Layout, Part, Row, RowAlign, Width};
use hub_protocol::{BigNumber, CantShow, DataQuality, List, Meter, Page, PageContent, Timestamp};

use crate::device::{Device, Link};

pub const WIDTH: usize = 48;
const BAR_CELLS: usize = 20;

/// `10/11/2026 20:00 UTC`.
pub fn nz_date_time(t: Timestamp) -> String {
    let d = t.get();
    format!(
        "{:02}/{:02}/{} {:02}:{:02} UTC",
        d.day(),
        u8::from(d.month()),
        d.year(),
        d.hour(),
        d.minute()
    )
}

fn rule(left: &str, right: &str) -> String {
    let used = left.chars().count() + right.chars().count();
    let fill = WIDTH.saturating_sub(used + 2).max(1);
    format!("{left} {} {right}", "-".repeat(fill))
}

fn bar(pct: f64) -> String {
    let filled = ((pct / 100.0) * BAR_CELLS as f64)
        .round()
        .clamp(0.0, BAR_CELLS as f64) as usize;
    format!("[{}{}]", "#".repeat(filled), ".".repeat(BAR_CELLS - filled))
}

/// The whole screen at `now`, by the display's clock.
pub fn screen(device: &Device, now: Timestamp) -> String {
    let mut out = Vec::new();
    out.push(rule("== DISPLAY", "368 x 448 =="));
    match &device.link {
        Link::NeverConnected => out.push("[STARTING] Connecting to the hub...".into()),
        Link::Online { last_sync } => out.push(format!("[ONLINE] Last sync {}", nz_date_time(*last_sync))),
        Link::Trouble {
            problem,
            since,
            failures,
        } => {
            out.push(format!("[OFFLINE] {}", problem.headline()));
            out.push(format!("  {}", problem.advice()));
            out.push(format!(
                "  Since {} ({} failed {})",
                nz_date_time(*since),
                failures,
                if *failures == 1 { "attempt" } else { "attempts" }
            ));
        }
    }
    let Some(held) = &device.held else {
        out.push("No data yet. The display shows pages once it has synced with the hub.".into());
        return out.join("\n") + "\n";
    };
    let held_for = held.received_at.seconds_until(now).max(0);
    if !matches!(device.link, Link::Online { .. }) {
        out.push(format!(
            "Showing saved data from {} ({} old)",
            nz_date_time(held.received_at),
            short_duration(held_for)
        ));
    }
    let snap = &held.snapshot;
    if snap.pages.is_empty() {
        out.push("No pages. Add some in the desktop app.".into());
    }
    let total = snap.pages.len();
    for (i, page) in snap.pages.iter().enumerate() {
        out.extend(render_page(page, i + 1, total, snap.generated_at, held_for));
    }
    out.join("\n") + "\n"
}

fn render_page(page: &Page, n: usize, total: usize, generated_at: Timestamp, held_for: i64) -> Vec<String> {
    let mut out = Vec::new();
    let fresh = Freshness::of(page, generated_at, held_for);
    let mut tag = page.data_quality.label().to_string();
    if fresh.is_stale() && page.data_quality.shows_figures() {
        tag = format!("STALE {tag}");
    }
    out.push(rule(
        &format!("-- Page {n}/{total}: {}", page.title),
        &format!("{tag} --"),
    ));
    if let Err(cant) = drawable(page) {
        // The standard card: the title above, and nothing else about the page.
        out.extend(cant.card_lines().iter().map(|l| format!("  {l}")));
        return out;
    }
    if !page.data_quality.shows_figures() {
        out.push(format!(
            "  {}",
            page.note.as_deref().unwrap_or("No data available")
        ));
        if page.data_quality == DataQuality::Unrecognised {
            out.push("  (unrecognised data quality from a newer hub, shown as unavailable)".into());
        }
        return out;
    }
    let Ok(Some(content)) = drawable(page) else {
        return out; // Handled above.
    };
    // Reset countdowns run on the hub's clock, plus the time this display has held the snapshot.
    let now_on_hub = generated_at.plus_seconds(held_for);
    match &content {
        PageContent::Meter(m) => draw_meter(m, now_on_hub, &mut out),
        PageContent::BigNumber(b) => draw_big_number(b, &mut out),
        PageContent::Text(t) => out.extend(wrap(&t.text, WIDTH - 2).into_iter().map(|l| format!("  {l}"))),
        PageContent::List(l) => draw_list(l, &mut out),
        PageContent::Layout(l) => {
            out.extend(layout_lines(l, WIDTH - 2).into_iter().map(|l| format!("  {l}")))
        }
        PageContent::Custom { .. } => unreachable!("drawable turns custom kinds into cards"),
    }
    let age = match fresh {
        Freshness::Never => "Never updated".to_string(),
        Freshness::Fresh { age_seconds } => format!("Updated {} ago", short_duration(age_seconds)),
        Freshness::Stale { age_seconds } => format!("STALE: updated {} ago", short_duration(age_seconds)),
    };
    match &page.note {
        Some(note) => out.push(format!("  {age} · {note}")),
        None => out.push(format!("  {age}")),
    }
    out
}

/// What this display can draw for a page. It knows the five ready-made shapes and no custom kinds,
/// so a custom kind is a card, as it is on any display whose firmware doesn't know it.
pub fn drawable(page: &Page) -> Result<Option<PageContent>, CantShow> {
    match page.content()? {
        Some(PageContent::Custom { .. }) => Err(CantShow::UnknownKind),
        other => Ok(other),
    }
}

fn draw_meter(m: &Meter, now_on_hub: Timestamp, out: &mut Vec<String>) {
    for it in &m.items {
        out.push(format!("  {}", it.label));
        let value = match it.percent {
            Some(p) => format!("{:>5}% {}", format_percent(p), bar(p)),
            None => format!("{:>6} {}", "--", "unknown"),
        };
        let reset = match it.resets_at {
            Some(r) if r > now_on_hub => {
                format!("  resets in {}", short_duration(now_on_hub.seconds_until(r)))
            }
            Some(_) => "  reset due".into(),
            None => String::new(),
        };
        out.push(format!("    {value}{reset}"));
    }
}

/// The figure as drawn: `decimals` places, or a dash when unknown. Never 0 for unknown.
pub fn big_number_text(b: &BigNumber) -> String {
    match b.value {
        Some(v) => format!("{:.*}", b.decimals.unwrap_or(0) as usize, v),
        None => "-".into(),
    }
}

fn draw_big_number(b: &BigNumber, out: &mut Vec<String>) {
    if let Some(c) = &b.caption {
        out.push(format!("  {c}"));
    }
    let unit = b.unit.as_deref().map(|u| format!(" {u}")).unwrap_or_default();
    out.push(format!("    {}{unit}", big_number_text(b)));
}

fn draw_list(l: &List, out: &mut Vec<String>) {
    if l.items.is_empty() {
        out.push("  (nothing listed)".into());
    }
    for it in &l.items {
        match &it.detail {
            Some(d) => out.push(format!("  - {} · {d}", it.text)),
            None => out.push(format!("  - {}", it.text)),
        }
    }
}

/// A layout as text: every part, in its place beside or under the others. Sizes and colours can't be
/// shown, and how many pixels things take is worked out by `hub_protocol::layout::place`, not here.
fn layout_lines(l: &Layout, width: usize) -> Vec<String> {
    stacked(&l.parts, width)
}

fn stacked(parts: &[Part], width: usize) -> Vec<String> {
    parts.iter().flat_map(|p| part_lines(p, width)).collect()
}

fn part_lines(part: &Part, width: usize) -> Vec<String> {
    match part {
        Part::Text(t) => aligned(t.text.as_deref().unwrap_or(layout::DASH), t.align, width),
        Part::Number(n) => aligned(&layout::number_words(n), n.align, width),
        Part::Bar(b) => {
            let cells = width.saturating_sub(2).max(1);
            let filled = b.percent.map_or(0.0, |p| p / 100.0 * cells as f64).round() as usize;
            vec![format!(
                "[{}{}]",
                "#".repeat(filled.min(cells)),
                ".".repeat(cells.saturating_sub(filled))
            )]
        }
        Part::Box(b) => {
            let inner = width.saturating_sub(4).max(1);
            let edge = format!("+{}+", "-".repeat(inner + 2));
            let mut out = vec![edge.clone()];
            out.extend(
                stacked(&b.parts, inner)
                    .iter()
                    .map(|l| format!("| {} |", padded(l, inner))),
            );
            out.push(edge);
            out
        }
        Part::Column(c) => stacked(&c.parts, width),
        Part::Row(r) => row_lines(r, width),
    }
}

/// Parts side by side, two spaces apart.
fn row_lines(row: &Row, width: usize) -> Vec<String> {
    const BETWEEN: usize = 2;
    const LEAST: usize = 6;
    let mut left = width.saturating_sub(BETWEEN * row.parts.len().saturating_sub(1));
    let share = |p: &Part| match p.width() {
        Some(Width::Fit) => None,
        Some(Width::Share(n)) => Some(usize::from(n)),
        None => Some(1),
    };
    // As on a display: first the parts that fit their words, leaving some room for the others, then shares.
    let mut widths = vec![0; row.parts.len()];
    let mut waiting = row.parts.len();
    for (p, w) in row.parts.iter().zip(&mut widths) {
        if share(p).is_none() {
            waiting -= 1;
            *w = natural(p).min(left.saturating_sub(LEAST * waiting)).max(1);
            left = left.saturating_sub(*w);
        }
    }
    let mut shares: usize = row.parts.iter().filter_map(share).sum();
    for (p, w) in row.parts.iter().zip(&mut widths) {
        if let Some(n) = share(p) {
            *w = (left * n / shares).max(1);
            left = left.saturating_sub(*w);
            shares -= n;
        }
    }
    let blocks: Vec<Vec<String>> = row
        .parts
        .iter()
        .zip(&widths)
        .map(|(p, w)| part_lines(p, *w))
        .collect();
    let high = blocks.iter().map(Vec::len).max().unwrap_or(0);
    (0..high)
        .map(|y| {
            let cells: Vec<String> = blocks
                .iter()
                .zip(&widths)
                .map(|(block, w)| {
                    let spare = high - block.len();
                    let above = match row.align.unwrap_or_default() {
                        RowAlign::Top => 0,
                        RowAlign::Middle => spare / 2,
                        RowAlign::Bottom => spare,
                    };
                    let line = y.checked_sub(above).and_then(|i| block.get(i));
                    padded(line.map_or("", String::as_str), *w)
                })
                .collect();
            cells.join(&" ".repeat(BETWEEN)).trim_end().to_string()
        })
        .collect()
}

/// How many characters wide a part is with its words on one line.
fn natural(part: &Part) -> usize {
    let widest = |parts: &[Part]| parts.iter().map(natural).max().unwrap_or(0);
    match part {
        Part::Text(t) => t.text.as_deref().unwrap_or(layout::DASH).chars().count(),
        Part::Number(n) => layout::number_words(n).chars().count(),
        Part::Bar(_) => 8,
        Part::Box(b) => widest(&b.parts) + 4,
        Part::Column(c) => widest(&c.parts),
        Part::Row(r) => r
            .parts
            .iter()
            .map(|p| natural(p) + 2)
            .sum::<usize>()
            .saturating_sub(2),
    }
}

fn aligned(words: &str, align: Option<Align>, width: usize) -> Vec<String> {
    wrap(words, width)
        .into_iter()
        .map(|l| {
            let spare = width.saturating_sub(l.chars().count());
            let before = match align.unwrap_or_default() {
                Align::Left => 0,
                Align::Centre => spare / 2,
                Align::Right => spare,
            };
            format!("{}{l}", " ".repeat(before))
        })
        .collect()
}

fn padded(line: &str, width: usize) -> String {
    format!("{line}{}", " ".repeat(width.saturating_sub(line.chars().count())))
}

/// Breaks text into lines of at most `width` characters, at spaces where it can.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split(' ') {
        let (have, add) = (line.chars().count(), word.chars().count());
        if have > 0 && have + 1 + add > width {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
        while line.chars().count() > width {
            let cut: String = line.chars().take(width).collect();
            let rest: String = line.chars().skip(width).collect();
            lines.push(cut);
            line = rest;
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

fn format_percent(p: f64) -> String {
    if (p - p.round()).abs() < 0.05 {
        format!("{:.0}", p)
    } else {
        format!("{:.1}", p)
    }
}

/// How many pages a rendered screen shows.
pub fn count_pages(screen: &str) -> usize {
    screen.lines().filter(|l| l.starts_with("-- Page ")).count()
}
