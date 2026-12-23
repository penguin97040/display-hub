//! The real Pages section and its New page dialog, from the same made-up hub as Displays.

use std::time::Instant;

use gpui::{prelude::*, AnyView, App, Window};
use hub_client::ClientError;
use hub_core::api::PageView;
use hub_core::Source;
use hub_protocol::{DataQuality, List, ListItem};

use super::displays::{after, guarded, model, stored, Hub, Shown};
use super::sample::{meter, page, words, DAY, HOUR, MINUTE};
use crate::app::Manager;
use crate::forms::Shape;
use crate::kit;
use crate::model::{Failure, Model, Outcome, Section, HUB_PAGE_LIMIT};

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
