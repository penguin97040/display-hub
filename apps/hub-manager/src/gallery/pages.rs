//! The real Pages section and its New page dialog, from the same made-up hub as Displays.

use std::time::Instant;

use gpui::{prelude::*, AnyView, App, Window};
use hub_client::ClientError;
use hub_core::api::PageView;
use hub_core::{Source, StoredContent};
use hub_protocol::{DataQuality, List, ListItem};
use hub_templates::{Imported, Refusal, Template};
use serde_json::{json, Value};

use super::displays::{after, display, guarded, model, package, stored, Hub, Shown};
use super::sample::{meter, now, page, words, DAY, HOUR, MINUTE};
use super::sheet::{
    power_filled, server_filled, tall_design, tall_figures, weather_design, weather_figures, windy_design,
};
use crate::app::Manager;
use crate::forms::{Shape, TemplateForm};
use crate::kit;
use crate::model::{
    Busy, Failure, ImportStep, Model, Outcome, ReplaceStep, Replacing, Section, HUB_PAGE_LIMIT,
};
use crate::templates_store::{LeftOut, ReadRefusal};

/// Pages, with this one selected and then whatever `then` does.
fn on(
    selected: &'static str,
    change: impl FnOnce(&mut Hub, &mut Vec<Shown>),
    then: impl FnOnce(&mut Model),
    cx: &mut App,
) -> AnyView {
    after(
        change,
        |m| {
            m.section = Section::Pages;
            m.begin_edit(selected, Instant::now());
            then(m);
        },
        cx,
    )
}

/// The usual pages, with this one selected.
fn plain(selected: &'static str, cx: &mut App) -> AnyView {
    on(selected, |_, _| {}, |_| {}, cx)
}

/// A page made from one of the app's templates, with these answers.
fn from_template(mut p: PageView, template: &str, answers: serde_json::Value) -> PageView {
    p.template = Some(template.into());
    p.settings = answers.as_object().cloned();
    p
}

fn list(items: &[(&str, &str)]) -> List {
    List {
        items: items
            .iter()
            .map(|(text, detail)| ListItem {
                text: text.to_string(),
                detail: (!detail.is_empty()).then(|| detail.to_string()),
            })
            .collect(),
    }
}

/// The page with this id.
fn find<'a>(hub: &'a mut Hub, id: &str) -> &'a mut PageView {
    hub.pages.iter_mut().find(|p| p.id == id).expect("a usual page")
}

pub fn number(_: &mut Window, cx: &mut App) -> AnyView {
    plain("queenstown-trip", cx)
}

pub fn note(_: &mut Window, cx: &mut App) -> AnyView {
    plain("note", cx)
}

pub fn custom(_: &mut Window, cx: &mut App) -> AnyView {
    plain("weather", cx)
}

pub fn live(_: &mut Window, cx: &mut App) -> AnyView {
    plain("pi-status", cx)
}

/// A meter typed in, with bars of its own.
pub fn bars(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        "water-tanks",
        |hub, _| {
            let tanks = meter(&[
                ("House", Some(64.0), None),
                ("Garden", Some(28.0), None),
                ("Shed", None, None),
            ]);
            hub.pages
                .push(stored(page("Water tanks", DataQuality::Manual, 2 * DAY, tanks)));
        },
        |_| {},
        cx,
    )
}

/// A usage page, made from its template and filled by a helper.
pub fn usage(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        "claude-usage",
        |hub, _| {
            let p = find(hub, "claude-usage");
            p.feed = Some("claude-max".into());
            let answers = serde_json::json!({
                "service": "claude-max", "source": "helper", "title": "Claude usage"
            });
            *p = from_template(p.clone(), "usage-limits/1", answers);
        },
        |_| {},
        cx,
    )
}

/// Makes the usage page a typed-in one.
fn typed_usage(hub: &mut Hub) {
    let p = find(hub, "claude-usage");
    p.feed = Some("claude-max".into());
    p.source = Source::Manual;
    // The bars its service has, which have ids of their own.
    let mut bars = meter(&[
        ("Five-hour", Some(42.0), Some(2 * HOUR + 10 * MINUTE)),
        ("Weekly", Some(91.0), Some(3 * DAY + 4 * HOUR)),
    ]);
    bars.items[0].id = "five-hour".into();
    bars.items[1].id = "weekly".into();
    let typed = stored(page("Claude usage", DataQuality::Manual, 2 * MINUTE, bars));
    p.content = typed.content;
    let answers = serde_json::json!({
        "service": "claude-max", "source": "manual", "title": "Claude usage"
    });
    *p = from_template(p.clone(), "usage-limits/1", answers);
}

/// The same typed in: the longest editor there is.
pub fn usage_typed_in(_: &mut Window, cx: &mut App) -> AnyView {
    on("claude-usage", |hub, _| typed_usage(hub), |_| {}, cx)
}

pub fn jobs(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        "today",
        |hub, _| {
            let jobs = list(&[
                ("Dentist", "2:30 pm"),
                ("Pick up parcel", ""),
                ("Call the plumber", "before 5"),
            ]);
            let p = stored(page("Today", DataQuality::Manual, HOUR, jobs));
            let answers = serde_json::json!({ "title": "Today" });
            hub.pages.push(from_template(p, "list/1", answers));
        },
        |_| {},
        cx,
    )
}

/// A helper's page that stopped getting updates.
pub fn out_of_date(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        "pi-status",
        |hub, _| {
            let p = find(hub, "pi-status");
            p.stale_after_seconds = 3600;
            if let Some(c) = &mut p.content {
                c.updated_at = Some(super::sample::now().plus_seconds(-2 * DAY));
            }
        },
        |_| {},
        cx,
    )
}

/// Pages with nothing on them yet: one waiting for its helper, one with nothing typed in.
pub fn waiting(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        "pi-status",
        |hub, _| {
            find(hub, "pi-status").content = None;
            find(hub, "queenstown-trip").content = None;
        },
        |_| {},
        cx,
    )
}

/// A usage page showing sample data, whose template this app doesn't have.
pub fn sample(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        "claude-usage",
        |hub, _| {
            let p = find(hub, "claude-usage");
            p.feed = Some("claude-max".into());
            p.source = Source::Demo;
            if let Some(c) = &mut p.content {
                c.quality = DataQuality::Demo;
            }
            p.template = Some("usage-limits/9".into());
        },
        |_| {},
        cx,
    )
}

pub fn none(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        "",
        |hub, displays| {
            hub.pages.clear();
            for d in displays {
                d.ticked.clear();
            }
        },
        |_| {},
        cx,
    )
}

/// One page, not on any display.
pub fn one(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        "note",
        |hub, displays| {
            hub.pages.retain(|p| p.id == "note");
            for d in displays {
                d.ticked.clear();
            }
        },
        |_| {},
        cx,
    )
}

pub fn limit(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        "count-9",
        |hub, _| {
            for i in hub.pages.len() + 1..=HUB_PAGE_LIMIT {
                hub.pages.push(stored(page(
                    &format!("Count {i}"),
                    DataQuality::Manual,
                    HOUR,
                    number_of(i),
                )));
            }
        },
        |_| {},
        cx,
    )
}

fn number_of(i: usize) -> hub_protocol::BigNumber {
    super::sample::number(Some(i as f64), 0, "", "things")
}

pub fn long(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        "long",
        |hub, displays| {
            let title = "The very long name of a page, as long as they go";
            let text = "Bins go out on Thursday night, the green one every week and the yellow and red ones in turn.";
            let mut p = stored(page(title, DataQuality::Manual, 23 * DAY + HOUR, words(text)));
            p.id = "long".into();
            hub.pages.insert(0, p);
            let mut p = stored(page(
                "Whakatauki",
                DataQuality::ProviderReported,
                MINUTE,
                words("One."),
            ));
            p.feed = Some("a-feed-with-the-longest-name-one-can-have".into());
            hub.pages.insert(1, p);
            for d in displays.iter_mut() {
                d.ticked.push("long".into());
            }
            displays[0].view.name = "The display on the shelf above the desk upstairs".into();
            displays[1].view.name = "Kitchen, next to the fridge, facing the table".into();
        },
        |_| {},
        cx,
    )
}

/// Types in a new number.
fn type_number(m: &mut Model, value: &str) {
    if let Some(Shape::BigNumber { value: v, .. }) = m
        .edit
        .as_mut()
        .and_then(|e| e.content.as_mut())
        .map(|c| &mut c.shape)
    {
        v.set(value);
    }
}

pub fn changed(window: &mut Window, cx: &mut App) -> AnyView {
    let scene = on("queenstown-trip", |_, _| {}, |m| type_number(m, "11"), cx);
    guarded(scene, window, cx)
}

pub fn form_error(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        "queenstown-trip",
        |_, _| {},
        |m| {
            type_number(m, "eleven");
            m.save_edit(Instant::now());
        },
        cx,
    )
}

pub fn saving(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        "queenstown-trip",
        |_, _| {},
        |m| {
            type_number(m, "11");
            m.save_edit(Instant::now());
        },
        cx,
    )
}

/// A save that didn't reach the hub: what was typed is still there.
pub fn not_saved(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        "queenstown-trip",
        |_, _| {},
        |m| {
            type_number(m, "11");
            m.save_edit(Instant::now());
            let error = ClientError::Unreachable("made up".into());
            m.finish(Err(Failure::Client(error)), Instant::now());
        },
        cx,
    )
}

/// The number was changed on another computer while it was being changed here.
pub fn elsewhere(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        "queenstown-trip",
        |_, _| {},
        |m| {
            type_number(m, "11");
            let mut news = m.last.clone();
            if let Some(p) = news
                .iter_mut()
                .flat_map(|r| &mut r.pages)
                .find(|p| p.id == "queenstown-trip")
            {
                p.content = stored(page("", DataQuality::Manual, MINUTE, number_of(10))).content;
            }
            m.finish(Ok(Outcome::Refreshed(news)), Instant::now());
        },
        cx,
    )
}

/// Its source was switched away from typed in, which deletes the number.
pub fn deletes(_: &mut Window, cx: &mut App) -> AnyView {
    on("queenstown-trip", |_, _| {}, choose_nothing, cx)
}

fn choose_nothing(m: &mut Model) {
    if let Some(e) = m.edit.as_mut() {
        e.source = Source::None;
    }
}

/// Its source was switched away from typed in, while another computer changed the number that deletes.
pub fn source_away(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        "queenstown-trip",
        |_, _| {},
        |m| {
            choose_nothing(m);
            let mut news = m.last.clone();
            if let Some(p) = news
                .iter_mut()
                .flat_map(|r| &mut r.pages)
                .find(|p| p.id == "queenstown-trip")
            {
                p.content = stored(page("", DataQuality::Manual, MINUTE, number_of(10))).content;
            }
            m.finish(Ok(Outcome::Refreshed(news)), Instant::now());
        },
        cx,
    )
}

/// Another page is selected while this one has changes.
pub fn discard(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        "queenstown-trip",
        |_, _| {},
        |m| {
            type_number(m, "11");
            m.select_page("note", Instant::now());
        },
        cx,
    )
}

/// A save failed after another page was opened, and that one has changes by now too.
pub fn aside(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        "queenstown-trip",
        |_, _| {},
        |m| {
            type_number(m, "11");
            m.save_edit(Instant::now());
            m.select_page("note", Instant::now());
            if let Some(text) = m
                .edit
                .as_mut()
                .and_then(|e| e.content.as_mut())
                .and_then(|c| c.text_mut())
            {
                text.set("Bins go out on Friday night.");
            }
            let error = ClientError::Unreachable("made up".into());
            m.finish(Err(Failure::Client(error)), Instant::now());
        },
        cx,
    )
}

/// The answer to a save was lost, and another page is selected.
pub fn discard_unsure(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        "queenstown-trip",
        |_, _| {},
        |m| {
            save_lost(m);
            m.select_page("note", Instant::now());
        },
        cx,
    )
}

/// Another page is selected while a save is under way, with more typed since.
pub fn discard_saving(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        "queenstown-trip",
        |_, _| {},
        |m| {
            type_number(m, "11");
            m.save_edit(Instant::now());
            type_number(m, "10");
            m.select_page("note", Instant::now());
        },
        cx,
    )
}

/// The changes were discarded after the answer to their save was lost.
pub fn discarded(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        "queenstown-trip",
        |_, _| {},
        |m| {
            save_lost(m);
            m.discard_edit(Instant::now());
        },
        cx,
    )
}

fn save_lost(m: &mut Model) {
    type_number(m, "11");
    m.save_edit(Instant::now());
    m.finish(Err(Failure::Client(ClientError::Timeout)), Instant::now());
}

/// Figures were saved just after another computer switched the page to sample data.
pub fn not_shown(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        "claude-usage",
        |hub, _| typed_usage(hub),
        |m| {
            let content = m.edit.as_mut().and_then(|e| e.content.as_mut());
            if let Some(row) = content.and_then(|c| c.meter_rows_mut()?.first_mut()) {
                row.percent.set("55");
            }
            m.save_edit(Instant::now());
            let mut news = m.last.clone();
            if let Some(r) = &mut news {
                let p = r
                    .pages
                    .iter_mut()
                    .find(|p| p.id == "claude-usage")
                    .expect("typed in");
                p.source = Source::Demo;
                p.settings = p.settings.take().map(|mut s| {
                    s.insert("source".into(), "demo".into());
                    s
                });
                if let Some(c) = &mut p.content {
                    c.quality = DataQuality::Demo;
                }
            }
            m.finish(Ok(Outcome::Refreshed(news)), Instant::now());
        },
        cx,
    )
}

/// A switch to sample data got its source to the hub, and not the figures.
pub fn half_saved(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        "claude-usage",
        |hub, _| {
            let p = find(hub, "claude-usage");
            p.feed = Some("claude-max".into());
            p.source = Source::None;
            p.content = None;
        },
        |m| {
            if let Some(e) = m.edit.as_mut() {
                e.source = Source::Demo;
            }
            m.save_edit(Instant::now());
            m.finish(Err(Failure::Client(ClientError::Timeout)), Instant::now());
            let mut news = m.last.clone();
            if let Some(r) = &mut news {
                let p = r
                    .pages
                    .iter_mut()
                    .find(|p| p.id == "claude-usage")
                    .expect("there");
                p.source = Source::Demo;
            }
            m.finish(Ok(Outcome::Refreshed(news)), Instant::now());
        },
        cx,
    )
}

/// The page being changed was removed on another computer.
pub fn gone(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        "queenstown-trip",
        |_, _| {},
        |m| {
            type_number(m, "11");
            let mut news = m.last.clone();
            if let Some(r) = &mut news {
                r.pages.retain(|p| p.id != "queenstown-trip");
            }
            m.finish(Ok(Outcome::Refreshed(news)), Instant::now());
        },
        cx,
    )
}

/// A change the hub can't make: another service would fill the page from another feed.
pub fn kind_change(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        "claude-usage",
        |hub, _| {
            let p = find(hub, "claude-usage");
            p.feed = Some("claude-max".into());
            let answers = serde_json::json!({
                "service": "claude-max", "source": "helper", "title": "Claude usage"
            });
            *p = from_template(p.clone(), "usage-limits/1", answers);
        },
        |m| {
            if let Some(f) = m.edit.as_mut().and_then(|e| e.form.as_mut()) {
                if let Some(i) = f.template.settings.iter().position(|s| s.key == "service") {
                    f.pick(i, "chatgpt-plus");
                }
            }
            m.save_edit(Instant::now());
        },
        cx,
    )
}

/// The "…" menu while the hub is being checked: what it would be asked to do has to wait.
pub fn menu_busy(window: &mut Window, cx: &mut App) -> AnyView {
    menu_of(window, cx, |m| {
        m.refresh();
    })
}

pub fn menu(window: &mut Window, cx: &mut App) -> AnyView {
    menu_of(window, cx, |_| {})
}

fn menu_of(window: &mut Window, cx: &mut App, then: impl FnOnce(&mut Model)) -> AnyView {
    let mut model = model(|_, _| {});
    model.section = Section::Pages;
    model.begin_edit("pi-status", Instant::now());
    then(&mut model);
    let view = cx.new(|cx| Manager::for_gallery(model, cx));
    view.update(cx, |view, cx| {
        kit::open_menu(view, "more-page".into(), window, cx);
    });
    view.into()
}

pub fn remove(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        "queenstown-trip",
        |_, _| {},
        |m| m.ask_remove_page("queenstown-trip"),
        cx,
    )
}

/// New page, with whatever `then` does in it.
fn adding(then: impl FnOnce(&mut Model), cx: &mut App) -> AnyView {
    on(
        "queenstown-trip",
        |_, _| {},
        |m| {
            m.open_new_page();
            then(m);
        },
        cx,
    )
}

fn pick(m: &mut Model, template: &str) {
    if let Some(i) = m.add.templates.iter().position(|t| t.id == template) {
        m.pick_template(i);
    }
}

/// The hub took the page.
fn added(m: &mut Model) {
    let refresh = m.last.clone();
    m.finish(
        Ok(Outcome::Added {
            refresh,
            failed: None,
        }),
        Instant::now(),
    );
}

pub fn new(_: &mut Window, cx: &mut App) -> AnyView {
    adding(|_| {}, cx)
}

pub fn new_form(_: &mut Window, cx: &mut App) -> AnyView {
    adding(|m| pick(m, "big-number/1"), cx)
}

pub fn new_usage(_: &mut Window, cx: &mut App) -> AnyView {
    adding(|m| pick(m, "usage-limits/1"), cx)
}

pub fn new_error(_: &mut Window, cx: &mut App) -> AnyView {
    adding(
        |m| {
            pick(m, "short-text/1");
            if let Some(f) = m.add.form.as_mut().and_then(|f| f.text_mut(0)) {
                f.set("A title that is too long, as it goes on for more than forty-eight characters");
            }
            m.submit_add();
        },
        cx,
    )
}

pub fn new_helper(_: &mut Window, cx: &mut App) -> AnyView {
    adding(Model::open_helper_page, cx)
}

pub fn new_helper_own_kind(_: &mut Window, cx: &mut App) -> AnyView {
    adding(
        |m| {
            m.open_helper_page();
            if let Some(f) = &mut m.add.helper_page {
                f.title.set("Flights");
                f.choose_kind(None);
                f.custom_kind.set("Flights");
            }
            m.submit_helper_page();
        },
        cx,
    )
}

/// The hub couldn't be reached: the form is still there to try again.
pub fn new_failed(_: &mut Window, cx: &mut App) -> AnyView {
    adding(
        |m| {
            pick(m, "big-number/1");
            m.submit_add();
            m.finish(Err(Failure::Client(ClientError::Timeout)), Instant::now());
        },
        cx,
    )
}

pub fn new_setup(_: &mut Window, cx: &mut App) -> AnyView {
    adding(
        |m| {
            pick(m, "pi-status/1");
            m.submit_add();
            added(m);
        },
        cx,
    )
}

pub fn new_feed(_: &mut Window, cx: &mut App) -> AnyView {
    adding(
        |m| {
            m.open_helper_page();
            if let Some(f) = &mut m.add.helper_page {
                f.title.set("Bus times");
                f.choose_kind(Some("list"));
                f.feed.set("bus-times-for-the-corner-stop");
            }
            m.submit_helper_page();
            added(m);
        },
        cx,
    )
}

/// Closing the window with a change that isn't saved.
pub fn closing(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        "queenstown-trip",
        |_, _| {},
        |m| {
            type_number(m, "11");
            m.may_close();
        },
        cx,
    )
}

/// Disconnecting with one.
pub fn disconnecting(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        "queenstown-trip",
        |_, _| {},
        |m| {
            type_number(m, "11");
            m.section = Section::Settings;
            m.forget();
        },
        cx,
    )
}

// Importing a template file. One story: `weather.json` holds `weather/1`, which makes a big number
// page called Weather.

fn template(value: Value) -> Template {
    Template::parse(&value.to_string()).unwrap_or_else(|e| panic!("a gallery template: {e}"))
}

/// A temperature, as the file's sample figures.
fn temperature() -> Value {
    json!({ "value": 17.5, "decimals": 1, "unit": "°C", "caption": "Outside" })
}

fn weather_as(description: &str, settings: Value, page: Value) -> Template {
    template(json!({
        "format": 1,
        "id": "weather/1",
        "name": "Weather",
        "description": description,
        "settings": settings,
        "pages": [page]
    }))
}

/// A page whose temperature is typed in: nothing to answer, and no feed.
fn weather_typed() -> Template {
    weather_as(
        "The temperature outside, typed in.",
        json!([]),
        json!({ "title": "Weather", "kind": "big_number", "source": "manual", "sample": temperature() }),
    )
}

fn weather_helper() -> Template {
    weather_as(
        "The temperature outside, sent by a helper.",
        json!([]),
        json!({
            "title": "Weather", "kind": "big_number", "source": "helper", "feed": "weather",
            "sample": temperature()
        }),
    )
}

fn weather_questions() -> Template {
    weather_as(
        "The temperature outside, typed in.",
        json!([
            { "key": "title", "label": "Title", "type": "text", "required": true,
              "max_length": 48, "default": "Weather" },
            { "key": "place", "label": "Where is the thermometer?", "type": "choice",
              "help": "Saved with the page.", "required": true, "default": "garden",
              "options": [
                  { "value": "garden", "label": "Garden" },
                  { "value": "balcony", "label": "Balcony" },
                  { "value": "porch", "label": "Porch" }
              ] }
        ]),
        json!({ "title": "{title}", "kind": "big_number", "source": "manual", "sample": temperature() }),
    )
}

fn weather_several() -> Template {
    template(json!({
        "format": 1,
        "id": "weather/1",
        "name": "Weather",
        "description": "The temperature outside, today's outlook and the days ahead.",
        "pages": [
            { "title": "Weather", "kind": "big_number", "source": "helper", "feed": "weather",
              "sample": temperature() },
            { "title": "Today's outlook", "kind": "text", "source": "manual",
              "sample": { "text": "Fine, with a light wind." } },
            { "title": "Days ahead", "kind": "list", "source": "manual",
              "sample": { "items": [
                  { "text": "Friday", "detail": "18 °C" },
                  { "text": "Saturday", "detail": "15 °C" }
              ] } }
        ]
    }))
}

/// A maker's own kind, which only their own firmware draws.
fn flights() -> Template {
    template(json!({
        "format": 1,
        "id": "flights/1",
        "name": "Flights",
        "description": "Aircraft passing nearby, sent by a helper.",
        "pages": [{
            "title": "Flights", "kind": "flights/1", "source": "helper", "feed": "flights",
            "sample": { "flights": [{ "flight": "AB123", "height_m": 9100 }] }
        }]
    }))
}

/// `words`, over and over, cut to exactly `len` characters with no space at the end.
fn filled(words: &str, len: usize) -> String {
    let mut out: String = words.chars().chain([' ']).cycle().take(len).collect();
    if out.ends_with(' ') {
        out.pop();
        out.push('.');
    }
    out
}

/// Every word of its own as long as the format allows.
fn weather_long() -> Template {
    use hub_templates::{MAX_DESCRIPTION_LEN, MAX_HELP_LEN, MAX_LABEL_LEN, MAX_NAME_LEN};

    let label = |words| filled(words, MAX_LABEL_LEN);
    template(json!({
        "format": 1,
        "id": "weather/1",
        "name": filled("Weather for the whole garden and the glasshouse", MAX_NAME_LEN),
        "description": filled(
            "The temperature outside, read from the thermometer by the back door each morning.",
            MAX_DESCRIPTION_LEN,
        ),
        "settings": [
            { "key": "title", "label": label("The title shown at the top of the page"),
              "type": "text", "required": true, "max_length": 48,
              "default": "Weather for the garden and the glasshouse today" },
            { "key": "place", "label": label("Where the thermometer that is read is kept"),
              "help": filled("Choose the place nearest to where it hangs, out of the sun.", MAX_HELP_LEN),
              "type": "choice", "required": true, "default": "glasshouse",
              "options": [
                  { "value": "glasshouse", "label": label("Inside the glasshouse, on the shelf by the door") },
                  { "value": "garden", "label": label("Out in the garden, under the old lemon tree") },
                  { "value": "porch", "label": "W".repeat(MAX_LABEL_LEN) }
              ] }
        ],
        "pages": [
            { "title": "{title}", "kind": "big_number", "source": "manual", "sample": temperature() }
        ]
    }))
}

fn imported(template: Template) -> Box<Imported> {
    Box::new(Imported {
        template,
        had_setup: false,
    })
}

/// Keeps a template as an imported one.
fn keep(m: &mut Model, t: Template) {
    m.add.imported.push(t.id.clone());
    m.add.templates.push(t);
}

/// New page over the usual hub, without its Weather page: that one is of another kind, on the same
/// feed and with the same title as the file's.
fn importing(then: impl FnOnce(&mut Model), cx: &mut App) -> AnyView {
    importing_over(|_| {}, then, cx)
}

fn importing_over(change: impl FnOnce(&mut Hub), then: impl FnOnce(&mut Model), cx: &mut App) -> AnyView {
    on(
        "queenstown-trip",
        |hub, _| {
            hub.pages.retain(|p| p.id != "weather");
            change(hub);
        },
        |m| {
            m.open_new_page();
            then(m);
        },
        cx,
    )
}

const FILE: &str = "weather.json";

/// The file checked, with its form, ready to add.
fn ready(m: &mut Model, file: Box<Imported>) {
    m.add.form = Some(TemplateForm::new(file.template.clone(), None));
    m.add.import = Some(ImportStep::Ready(file));
    m.add.import_file = FILE.into();
}

fn show(t: Template, cx: &mut App) -> AnyView {
    importing(|m| ready(m, imported(t)), cx)
}

pub fn new_imported(_: &mut Window, cx: &mut App) -> AnyView {
    adding(
        |m| {
            keep(m, weather_typed());
            keep(m, flights());
        },
        cx,
    )
}

pub fn new_left_out(_: &mut Window, cx: &mut App) -> AnyView {
    adding(
        |m| {
            m.add.left_out = vec![LeftOut {
                // As loading says it of a saved copy that was changed by hand.
                file: "t-weather_1.json".into(),
                why: "It has a mistake in it: format: missing; add \"format\": 1".into(),
            }];
        },
        cx,
    )
}

pub fn import_reading(_: &mut Window, cx: &mut App) -> AnyView {
    importing(|m| m.busy = Some(Busy::ReadingTemplate), cx)
}

pub fn import_typed(_: &mut Window, cx: &mut App) -> AnyView {
    show(weather_typed(), cx)
}

pub fn import_form(_: &mut Window, cx: &mut App) -> AnyView {
    show(weather_questions(), cx)
}

pub fn import_form_error(_: &mut Window, cx: &mut App) -> AnyView {
    importing(
        |m| {
            ready(m, imported(weather_questions()));
            if let Some(f) = m.add.form.as_mut().and_then(|f| f.text_mut(0)) {
                f.set("A title that is too long, as it goes on for more than forty-eight characters");
            }
            m.submit_add();
        },
        cx,
    )
}

pub fn import_helper(_: &mut Window, cx: &mut App) -> AnyView {
    show(weather_helper(), cx)
}

pub fn import_feed_in_use(_: &mut Window, cx: &mut App) -> AnyView {
    importing_over(
        |hub| {
            let reading = super::sample::number(Some(16.0), 0, "°C", "Outside");
            let mut p = stored(page(
                "Outside temperature",
                DataQuality::ProviderReported,
                6 * MINUTE,
                reading,
            ));
            p.id = "weather".into();
            p.feed = Some("weather".into());
            hub.pages.push(p);
        },
        |m| ready(m, imported(weather_helper())),
        cx,
    )
}

pub fn import_setup(_: &mut Window, cx: &mut App) -> AnyView {
    importing(
        |m| {
            let mut file = imported(weather_helper());
            file.had_setup = true;
            ready(m, file);
        },
        cx,
    )
}

pub fn import_own_kind(_: &mut Window, cx: &mut App) -> AnyView {
    show(flights(), cx)
}

pub fn import_several(_: &mut Window, cx: &mut App) -> AnyView {
    show(weather_several(), cx)
}

pub fn import_long(_: &mut Window, cx: &mut App) -> AnyView {
    importing(
        |m| {
            ready(m, imported(weather_long()));
            // As long as a file name is shown.
            m.add.import_file = "weather-for-the-garden-and-glasshou.json".into();
        },
        cx,
    )
}

pub fn import_adding(_: &mut Window, cx: &mut App) -> AnyView {
    importing(
        |m| {
            ready(m, imported(weather_typed()));
            m.submit_add();
        },
        cx,
    )
}

/// The page is added: how to feed it, with the file's sample to try.
pub fn import_feed(_: &mut Window, cx: &mut App) -> AnyView {
    importing(
        |m| {
            ready(m, imported(weather_helper()));
            m.submit_add();
            added(m);
        },
        cx,
    )
}

pub fn import_replace(_: &mut Window, cx: &mut App) -> AnyView {
    importing(
        |m| {
            keep(m, weather_typed());
            m.add.import = Some(ImportStep::Replace(imported(weather_helper())));
            m.add.import_file = FILE.into();
        },
        cx,
    )
}

pub fn import_remove(_: &mut Window, cx: &mut App) -> AnyView {
    adding(
        |m| {
            keep(m, weather_typed());
            m.ask_remove_template("weather/1");
        },
        cx,
    )
}

/// "Export as a file…" over Pages, with the page it is for selected.
fn exporting(
    selected: &'static str,
    change: impl FnOnce(&mut Hub),
    then: impl FnOnce(&mut Model),
    cx: &mut App,
) -> AnyView {
    let mut model = model(|hub, _| change(hub));
    model.section = Section::Pages;
    then(&mut model);
    model.begin_edit(selected, Instant::now());
    cx.new(|cx| {
        let mut view = Manager::for_gallery(model, cx);
        view.show_export(selected);
        view
    })
    .into()
}

/// A helper's page that no template made.
pub fn export(_: &mut Window, cx: &mut App) -> AnyView {
    exporting("pi-status", |_| {}, |_| {}, cx)
}

/// A page made from the imported weather template.
pub fn export_form(_: &mut Window, cx: &mut App) -> AnyView {
    exporting(
        "weather",
        |hub| {
            hub.pages.retain(|p| p.id != "weather");
            let reading = super::sample::number(Some(16.0), 0, "°C", "Outside");
            let p = stored(page(
                "Weather",
                DataQuality::ProviderReported,
                6 * MINUTE,
                reading,
            ));
            hub.pages.push(from_template(p, "weather/1", json!({})));
        },
        |m| keep(m, weather_helper()),
        cx,
    )
}

/// The chosen file, refused.
fn refused(why: ReadRefusal, cx: &mut App) -> AnyView {
    importing(
        |m| {
            m.add.import = Some(ImportStep::Refused {
                file: FILE.into(),
                why,
            });
        },
        cx,
    )
}

pub fn import_cant_open(_: &mut Window, cx: &mut App) -> AnyView {
    refused(ReadRefusal::CantOpen, cx)
}

pub fn import_too_big(_: &mut Window, cx: &mut App) -> AnyView {
    refused(ReadRefusal::Refused(Refusal::TooBig { bytes: 48 * 1024 }), cx)
}

pub fn import_not_a_template(_: &mut Window, cx: &mut App) -> AnyView {
    refused(ReadRefusal::Refused(Refusal::NotATemplate), cx)
}

pub fn import_newer(_: &mut Window, cx: &mut App) -> AnyView {
    refused(ReadRefusal::Refused(Refusal::NewerFormat), cx)
}

pub fn import_hidden(_: &mut Window, cx: &mut App) -> AnyView {
    refused(
        ReadRefusal::Refused(Refusal::Hidden("pages[0].title: U+202E at character 4".into())),
        cx,
    )
}

pub fn import_built_in(_: &mut Window, cx: &mut App) -> AnyView {
    refused(ReadRefusal::Refused(Refusal::BuiltInId("meter/1".into())), cx)
}

pub fn import_too_many(_: &mut Window, cx: &mut App) -> AnyView {
    refused(ReadRefusal::Refused(Refusal::TooManyPages(14)), cx)
}

pub fn import_unknown_kind(_: &mut Window, cx: &mut App) -> AnyView {
    refused(ReadRefusal::Refused(Refusal::UnknownKind("gauge".into())), cx)
}

pub fn import_mistake(_: &mut Window, cx: &mut App) -> AnyView {
    refused(
        ReadRefusal::Refused(Refusal::Mistake("format: missing; add \"format\": 1".into())),
        cx,
    )
}

// Custom layout pages. The same story: here `weather.json` makes a `layout` page called Weather, which a
// helper fills from the feed `weather`.

/// The Display firmware that draws a layout, and the one before it.
const DRAWS_LAYOUT: &str = "0.2.0";
const BEFORE_LAYOUT: &str = "0.1.1";

fn on_firmware(d: &mut Shown, version: &str) {
    if let Some(info) = &mut d.view.device {
        info.firmware_version = version.into();
    }
    if let Some(f) = &mut d.view.firmware {
        f.offer = None;
    }
}

/// Desk and Kitchen both on firmware that shows every page, so there is nothing to say about them.
fn up_to_date(hub: &mut Hub, displays: &mut [Shown]) {
    hub.packages.insert(0, package('c', DRAWS_LAYOUT, None));
    for d in displays {
        on_firmware(d, DRAWS_LAYOUT);
    }
}

/// Desk can show a layout, Kitchen needs the update that waits for it, and nothing can be told about
/// Workshop, whose firmware comes from another maker.
fn mixed(hub: &mut Hub, displays: &mut Vec<Shown>) {
    up_to_date(hub, displays);
    let kitchen = &mut displays[1];
    on_firmware(kitchen, BEFORE_LAYOUT);
    if let Some(f) = &mut kitchen.view.firmware {
        f.available_package_id = Some("c".repeat(64));
    }
    let mut workshop = display("workshop", "Workshop", "1.2.0", 2 * MINUTE, &["note"]);
    if let Some(info) = &mut workshop.view.device {
        info.device_type = "kea-displays-panel".into();
        info.hardware_revision = "panel-v1".into();
        if let Some(f) = &mut info.firmware {
            f.key_ids = vec!["0123456789abcdef".into()];
        }
    }
    displays.push(workshop);
}

/// Puts the Weather layout page in the place of the usual one, on every display. `figures` are what
/// its helper last sent.
fn weather_layout(hub: &mut Hub, displays: &mut [Shown], design: Value, figures: Option<Value>) {
    let p = find(hub, "weather");
    p.kind = "layout".into();
    p.source = Source::Helper;
    p.feed = Some("weather".into());
    p.design = Some(design);
    p.content = figures.map(|data| StoredContent {
        quality: DataQuality::ProviderReported,
        updated_at: Some(now().plus_seconds(-6 * MINUTE)),
        data: Some(data),
        note: None,
    });
    for d in displays {
        d.ticked.push("weather".into());
    }
}

/// A template with these `layout` pages.
fn layout_template(pages: Value) -> Template {
    template(json!({
        "format": 1,
        "id": "weather/1",
        "name": "Weather",
        "description": "The weather today and for three days, sent by a helper.",
        "pages": pages
    }))
}

fn layout_page(title: &str, feed: &str, design: Value, sample: Value) -> Value {
    json!({
        "title": title, "kind": "layout", "source": "helper", "feed": feed,
        "design": design, "sample": sample
    })
}

fn weather_as_layout(design: Value, sample: Value) -> Template {
    layout_template(json!([layout_page("Weather", "weather", design, sample)]))
}

/// The three examples of the design in one file.
fn three_layouts() -> Template {
    layout_template(json!([
        layout_page("Weather", "weather", weather_design(), weather_figures()),
        layout_page("Home power", "power", power_filled(), json!({})),
        layout_page("Home server", "server", server_filled(), json!({})),
    ]))
}

fn import_over(
    change: impl FnOnce(&mut Hub, &mut Vec<Shown>),
    t: Template,
    then: impl FnOnce(&mut Model),
    cx: &mut App,
) -> AnyView {
    on(
        "queenstown-trip",
        |hub, displays| {
            hub.pages.retain(|p| p.id != "weather");
            change(hub, displays);
        },
        |m| {
            m.open_new_page();
            ready(m, imported(t));
            then(m);
        },
        cx,
    )
}

pub fn import_layout(_: &mut Window, cx: &mut App) -> AnyView {
    let t = weather_as_layout(weather_design(), weather_figures());
    import_over(|hub, displays| up_to_date(hub, displays), t, |_| {}, cx)
}

pub fn import_layout_scrolls(_: &mut Window, cx: &mut App) -> AnyView {
    let t = weather_as_layout(tall_design(), tall_figures());
    import_over(|hub, displays| up_to_date(hub, displays), t, |_| {}, cx)
}

pub fn import_layout_displays(_: &mut Window, cx: &mut App) -> AnyView {
    let t = weather_as_layout(weather_design(), weather_figures());
    import_over(mixed, t, |_| {}, cx)
}

/// The hub is from before Custom layout pages, so the file is refused.
pub fn import_layout_old_hub(_: &mut Window, cx: &mut App) -> AnyView {
    importing(
        |m| {
            if let Some(r) = &mut m.last {
                r.status.version = BEFORE_LAYOUT.into();
            }
            m.add.import = Some(ImportStep::HubTooOld {
                file: FILE.into(),
                hub: BEFORE_LAYOUT.into(),
            });
            m.add.import_file = FILE.into();
        },
        cx,
    )
}

/// The Weather layout page's panel, with a display to update and one that can't be told about.
pub fn layout(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        "weather",
        |hub, displays| {
            mixed(hub, displays);
            weather_layout(hub, displays, weather_design(), Some(weather_figures()));
        },
        |_| {},
        cx,
    )
}

/// Before its helper has sent anything.
pub fn layout_waiting(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        "weather",
        |hub, displays| {
            up_to_date(hub, displays);
            weather_layout(hub, displays, weather_design(), None);
        },
        |_| {},
        cx,
    )
}

/// Replace the design over the Weather page, at this step with this file.
fn replacing(file: Template, step: ReplaceStep, then: impl FnOnce(&mut Model), cx: &mut App) -> AnyView {
    on(
        "weather",
        |hub, displays| {
            up_to_date(hub, displays);
            weather_layout(hub, displays, weather_design(), Some(weather_figures()));
        },
        |m| {
            m.replace = Some(Replacing {
                page: "weather".into(),
                title: "Weather".into(),
                file: FILE.into(),
                template: Some(file),
                // The first page of the file, once it is settled which goes in.
                chosen: matches!(step, ReplaceStep::Ready { .. }).then_some(0),
                step,
            });
            then(m);
        },
        cx,
    )
}

fn ready_to_replace(new_keys: &[&str]) -> ReplaceStep {
    ReplaceStep::Ready {
        new_keys: new_keys.iter().map(|k| k.to_string()).collect(),
    }
}

pub fn replace(_: &mut Window, cx: &mut App) -> AnyView {
    let file = weather_as_layout(weather_design(), weather_figures());
    replacing(file, ready_to_replace(&[]), |_| {}, cx)
}

/// The new design shows the wind, which the helper doesn't send.
pub fn replace_new_keys(_: &mut Window, cx: &mut App) -> AnyView {
    let mut sample = weather_figures();
    if let Some(figures) = sample.as_object_mut() {
        figures.remove("rain");
    }
    sample["wind"] = json!(25);
    let file = weather_as_layout(windy_design(), sample);
    replacing(file, ready_to_replace(&["wind"]), |_| {}, cx)
}

pub fn replace_choose(_: &mut Window, cx: &mut App) -> AnyView {
    replacing(three_layouts(), ReplaceStep::Choose(vec![0, 1, 2]), |_| {}, cx)
}

pub fn replace_none(_: &mut Window, cx: &mut App) -> AnyView {
    replacing(weather_several(), ReplaceStep::NoLayout, |_| {}, cx)
}

pub fn replace_working(_: &mut Window, cx: &mut App) -> AnyView {
    let file = weather_as_layout(weather_design(), weather_figures());
    let busy = |m: &mut Model| m.busy = Some(Busy::ReplacingDesign);
    replacing(file, ready_to_replace(&[]), busy, cx)
}

#[cfg(test)]
mod tests {
    use hub_templates::{MAX_DESCRIPTION_LEN, MAX_LABEL_LEN, MAX_NAME_LEN};

    use super::*;
    use crate::gallery::sheet::weather_filled;

    #[test]
    fn every_made_up_template_passes_the_checks() {
        for t in [weather_typed(), weather_helper(), weather_questions(), flights()] {
            assert_eq!(t.setup, None, "{}", t.id);
            assert_eq!(t.pages.len(), 1, "{}", t.id);
        }
        assert_eq!(weather_several().pages.len(), 3);
    }

    #[test]
    fn the_layout_templates_are_made_up_whole() {
        for t in [
            weather_as_layout(weather_design(), weather_figures()),
            weather_as_layout(windy_design(), weather_figures()),
            weather_as_layout(tall_design(), tall_figures()),
            three_layouts(),
        ] {
            assert!(t.pages.iter().all(|p| p.design.is_some() && p.sample.is_some()));
        }
        assert_eq!(three_layouts().pages.len(), 3);
    }

    #[test]
    fn the_made_up_layouts_read_as_a_display_reads_them() {
        for data in [weather_filled(), power_filled(), server_filled()] {
            hub_protocol::layout::read(&data).expect("a layout");
        }
    }

    #[test]
    fn the_long_template_is_as_long_as_the_format_allows() {
        let t = weather_long();
        assert_eq!(t.name.chars().count(), MAX_NAME_LEN);
        assert_eq!(t.description.chars().count(), MAX_DESCRIPTION_LEN);
        let place = t.field("place").expect("the choice");
        assert!(place
            .options
            .iter()
            .all(|o| o.label.chars().count() == MAX_LABEL_LEN));
    }
}
