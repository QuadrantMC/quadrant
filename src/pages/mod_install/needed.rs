//! What comes along with a mod, a resource pack or a shader: what it needs, what goes well with it, and
//! what in the picked modpack it doesn't work with. The form's Download
//! installs what is needed without asking, and of the rest what is ticked.

use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, Div, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px, rems,
};
use gpui_component::{h_flex, v_flex};
use quadrant_core::{
    install::{
        FileChoice, ProjectRef,
        plan::{InstallPlan, Wish},
    },
    models::ModLoader,
    modpacks::items::PackItem,
    providers::{FileQuery, Project, ProjectFile, ReleaseType},
};

use super::{InstallViewEvent, ModInstallView, OpenInstall, OpenedFrom};
use crate::{
    assets::MdIcon,
    backend::Backend,
    i18n::{describe, t, t_with},
    installs::clash_text,
    loadable::Loadable,
    pages::mod_ui,
    prefs::Prefs,
    snackbar::{self, SnackbarKind},
    theme::{self, Colors},
    widgets,
};

pub(super) struct Needed {
    plan: Loadable<Plan>,
    /// Those of the suggested mods the user ticked.
    extras: Vec<Arc<Project>>,
    /// Counts the plans asked for, so only the newest one's answer shows.
    asked: usize,
}

/// What an [`InstallPlan`] says, for the page to show.
#[derive(Debug, Default)]
struct Plan {
    /// How many files are downloaded.
    downloads: usize,
    /// Whether what was asked for comes as a beta or an alpha that nobody picked.
    is_prerelease: bool,
    rows: Vec<Row>,
    optional: Vec<Arc<Project>>,
    clashes: Vec<SharedString>,
}

#[derive(Debug, PartialEq)]
struct Row {
    name: String,
    /// `None` for one that no provider's answer was about.
    project: Option<Arc<Project>>,
    comes: Comes,
}

/// How a mod that is needed gets there.
#[derive(Debug, PartialEq)]
enum Comes {
    Along(Option<ProjectFile>),
    /// It is there.
    Here,
    /// It is there and off.
    TurnedOn,
    /// It can't be had, and why.
    Missing(SharedString),
}

impl Plan {
    fn new(plan: InstallPlan) -> Self {
        let turned_on = |project: &Project| {
            plan.turned_on.iter().any(|it| match &it.item {
                PackItem::Mod { source, id } => *source == project.source && *id == project.id,
                PackItem::File(_) => false,
            })
        };
        let present = plan.present.iter().map(|project| Row {
            name: project.name.clone(),
            project: Some(Arc::new(project.clone())),
            comes: if turned_on(project) {
                Comes::TurnedOn
            } else {
                Comes::Here
            },
        });
        let along = plan.came_along().map(|file| Row {
            name: file.details.name.clone(),
            project: Some(Arc::new(file.details.clone())),
            comes: Comes::Along(file.listed.clone()),
        });
        // What the present ones need in turn, which only their jars say.
        let deeper = plan.turned_on.iter().filter(|it| {
            let mut present = plan.present.iter();
            !present.any(|project| turned_on(project) && project.name == it.name)
        });
        let deeper = deeper.map(|it| Row {
            name: it.name.clone(),
            project: None,
            comes: Comes::TurnedOn,
        });
        let missing = plan.missing.iter().map(|it| Row {
            name: it.name.clone(),
            project: None,
            comes: Comes::Missing(describe(anyhow::anyhow!(it.reason.clone()))),
        });
        let asked = plan.files.iter().filter(|file| file.needed_by.is_empty());
        Self {
            downloads: plan.files.len(),
            is_prerelease: asked
                .filter_map(|file| file.listed.as_ref())
                .any(|listed| listed.release_type != ReleaseType::Release),
            rows: along.chain(present).chain(deeper).chain(missing).collect(),
            optional: plan.optional.iter().cloned().map(Arc::new).collect(),
            clashes: plan.clashes.iter().map(clash_text).collect(),
        }
    }
}

impl Needed {
    pub fn new() -> Self {
        Self {
            plan: Loadable::Idle,
            extras: Vec::new(),
            asked: 0,
        }
    }

    /// Forgets the ticked mods, which were of the provider that was left.
    pub fn forget_extras(&mut self) {
        self.extras.clear();
    }

    fn has_extra(&self, project: &Project) -> bool {
        self.extras.iter().any(|extra| is_same(extra, project))
    }

    /// The suggested mods, whether ticked or not, each in one place.
    fn suggested(&self) -> Vec<Arc<Project>> {
        let Loadable::Ready(plan) = &self.plan else {
            return self.extras.clone();
        };
        let unticked = plan.optional.iter().filter(|it| !self.has_extra(it));
        let mut all: Vec<_> = self.extras.iter().chain(unticked).cloned().collect();
        all.sort_by_key(|project| project.name.to_lowercase());
        all
    }

    /// How many files Download gets.
    pub fn downloads(&self) -> usize {
        match &self.plan {
            Loadable::Ready(plan) => plan.downloads,
            Loadable::Idle | Loadable::Loading | Loadable::Failed(_) => 1,
        }
    }
}

fn is_same(a: &Project, b: &Project) -> bool {
    a.source == b.source && a.id == b.id
}

impl ModInstallView {
    /// The ticked mods as something to install into the modpack, for the picked
    /// version and loader.
    pub(super) fn extra_wishes(&self, cx: &App) -> Vec<Wish> {
        if !self.goes_into_pack(cx) {
            return Vec::new();
        }
        let version = self.version.read(cx).selected_value();
        let loader = self.loader.read(cx).selected_value().copied();
        let extras = self.needed.extras.iter().filter_map(|extra| {
            Some(Wish {
                project: ProjectRef {
                    provider: extra.source.site()?,
                    id: extra.id.clone(),
                },
                file: FileChoice::Newest {
                    minecraft: version.filter(|version| !version.is_empty())?.clone(),
                    loader: loader.unwrap_or(ModLoader::Unknown),
                    record: None,
                },
            })
        });
        extras.collect()
    }

    /// Whether it goes into a modpack, so that something can come along.
    pub(super) fn goes_into_pack(&self, cx: &App) -> bool {
        self.picked(cx).is_some()
    }

    /// Finds out what comes along after another version, loader, modpack, file
    /// or provider was picked.
    pub(super) fn plan_again(&mut self, cx: &mut Context<Self>) {
        self.needed.plan = Loadable::Loading;
        self.keep_plan(cx);
    }

    /// Finds it out while what was found before still shows, after something
    /// changed that may make no difference.
    pub(super) fn keep_plan(&mut self, cx: &mut Context<Self>) {
        self.needed.asked += 1;
        let asked = self.needed.asked;
        let request = self
            .request(cx)
            .filter(|_| self.goes_into_pack(cx) && !self.installing(cx));
        let wishes = request.and_then(|request| Some((request.modpack.clone()?, request.wishes())));
        let Some((modpack, Ok(wishes))) = wishes else {
            if matches!(self.needed.plan, Loadable::Loading) {
                self.needed.plan = Loadable::Idle;
            }
            return;
        };
        let with_extras = wishes.len() > 1;
        let task = Backend::global(cx).run(cx, move |host| async move {
            host.plan_install(&modpack, &wishes).await
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.needed.asked != asked {
                    return;
                }
                match result {
                    Ok(plan) => this.needed.plan = Loadable::Ready(Plan::new(plan)),
                    // One of the ticked mods may be what can't be had, and the
                    // last one was the only new one.
                    Err(error) if with_extras => {
                        this.needed.extras.pop();
                        snackbar::show(cx, SnackbarKind::Error, describe(error));
                        this.keep_plan(cx);
                    }
                    Err(error) => this.needed.plan = Loadable::Failed(describe(error)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Drops the ticked mods that the picked modpack has by now.
    pub(super) fn drop_installed_extras(&mut self, cx: &App) {
        if let Some(modpack) = self.selected_modpack(cx) {
            let extras = &mut self.needed.extras;
            extras.retain(|extra| extra.installed_in(&modpack.mods).is_none());
        }
    }

    fn toggle_extra(&mut self, project: &Arc<Project>, cx: &mut Context<Self>) {
        if self.installing(cx) {
            return;
        }
        if self.needed.has_extra(project) {
            let extras = &mut self.needed.extras;
            extras.retain(|extra| !is_same(extra, project));
        } else {
            self.needed.extras.push(project.clone());
        }
        self.keep_plan(cx);
        cx.notify();
    }

    /// What the user should know before the install, beside the form.
    pub(super) fn needed_notes(&self) -> Vec<SharedString> {
        match &self.needed.plan {
            Loadable::Ready(plan) => {
                let nobody_picked = self.file_id.is_none() && self.files.picked().is_none();
                let test_version =
                    (plan.is_prerelease && nobody_picked).then(|| t("installsPrerelease"));
                plan.clashes.iter().cloned().chain(test_version).collect()
            }
            Loadable::Failed(error) => vec![error.clone()],
            Loadable::Idle | Loadable::Loading => Vec::new(),
        }
    }

    /// What comes along with what goes into a modpack.
    pub(super) fn render_needed(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.goes_into_pack(cx) {
            return None;
        }
        let round = Prefs::global(cx).clip_icons;
        let rows: Vec<_> = match &self.needed.plan {
            Loadable::Ready(plan) => plan
                .rows
                .iter()
                .enumerate()
                .map(|(index, row)| self.render_needed_row(index, row, round, cx))
                .collect(),
            Loadable::Idle | Loadable::Loading | Loadable::Failed(_) => Vec::new(),
        };
        let suggested: Vec<_> = self
            .needed
            .suggested()
            .iter()
            .enumerate()
            .map(|(index, project)| self.render_suggested(index, project, round, cx))
            .collect();
        if rows.is_empty() && suggested.is_empty() {
            return None;
        }
        Some(
            v_flex()
                .gap_3()
                .when(!rows.is_empty(), |this| {
                    this.child(section("alsoNeeded", rows))
                })
                .when(!suggested.is_empty(), |this| {
                    this.child(section("goesWellWith", suggested))
                })
                .into_any_element(),
        )
    }

    fn render_needed_row(
        &self,
        index: usize,
        row: &Row,
        round: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = theme::palette();
        let good = |key| {
            widgets::badge(
                t(key),
                Some(MdIcon::Check),
                p.synced_badge_fill,
                p.synced_badge_text,
            )
        };
        let (says, badge): (SharedString, Option<Div>) = match &row.comes {
            Comes::Along(Some(file)) => (
                t_with("installedWithIt", &[("file", &file.name)]),
                mod_ui::release_badge(file.release_type),
            ),
            Comes::Along(None) => (t("installedWithItUnnamed"), None),
            Comes::Here => (SharedString::default(), Some(good("inModpackAlready"))),
            Comes::TurnedOn => (t("turnedOnWithIt"), None),
            Comes::Missing(reason) => (
                t_with("cantComeAlong", &[("reason", reason)]),
                Some(widgets::badge(
                    t("neededMissing"),
                    None,
                    p.curseforge_pill_fill,
                    p.curseforge_pill_text,
                )),
            ),
        };
        let icon = row.project.as_ref().map_or("", |it| &it.mod_icon_url);
        let line = line(icon, &row.name, says, round).children(badge.map(|it| it.flex_none()));
        let Some(project) = row.project.clone() else {
            return line.into_any_element();
        };
        let opens = line
            .id(("needed", index))
            .debug_selector(|| format!("needed-{}", project.name));
        let opens = widgets::glow(opens, Colors::new(p.card, p.card_hover, p.text));
        opens
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.open_page_of(&project, cx)))
            .into_any_element()
    }

    fn render_suggested(
        &self,
        index: usize,
        project: &Arc<Project>,
        round: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = theme::palette();
        let ticked = self.needed.has_extra(project);
        let row = line(
            &project.mod_icon_url,
            &project.name,
            t("optionalMod"),
            round,
        )
        .child(widgets::checkbox(("extra-box", index), ticked))
        .id(("extra", index))
        .debug_selector(|| format!("extra-{}", project.name));
        let project = project.clone();
        widgets::glow(row, Colors::new(p.card, p.card_hover, p.text))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_extra(&project, cx)))
            .into_any_element()
    }

    fn open_page_of(&self, project: &Arc<Project>, cx: &mut Context<Self>) {
        cx.emit(InstallViewEvent::Open(OpenInstall {
            item: project.clone(),
            twin: None,
            keeps_source: false,
            target: self.picked(cx).map(str::to_string),
            location: None,
            wanted: FileQuery::default(),
            from: OpenedFrom::Link { file_id: None },
        }));
    }
}

fn section(title: &str, rows: Vec<AnyElement>) -> Div {
    widgets::panel()
        .p_5()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .text_size(px(13.))
                .font_weight(FontWeight::EXTRA_BOLD)
                .text_color(theme::palette().text_muted)
                .child(t(title)),
        )
        .children(rows)
}

/// A mod's icon and name over what is said of it, in a row for more.
fn line(icon: &str, name: &str, says: SharedString, round: bool) -> Div {
    h_flex()
        .w_full()
        .min_w_0()
        .p_3()
        .gap_3()
        .items_center()
        .rounded(theme::radius_tile())
        .map(theme::card)
        .child(mod_ui::mod_icon(icon, name, rems(2.5), round))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_sm()
                        .font_weight(FontWeight::EXTRA_BOLD)
                        .child(name.to_string()),
                )
                .when(!says.is_empty(), |this| {
                    this.child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(theme::palette().text_muted)
                            .child(says),
                    )
                }),
        )
}

#[cfg(test)]
mod tests {
    use quadrant_core::{
        install::plan::{Clash, Unavailable},
        models::{ModSource, ModType},
        modpacks::needs::RelatedMod,
    };

    use super::*;
    use crate::{
        pages::{
            install_location::Place,
            mod_install::{
                choices::tests::{offer_offline, pick},
                tests::opened,
            },
            search::logic::tests::{modpack, result},
        },
        test_app,
    };

    /// A mod at Modrinth with an id that none can have there, so nobody is
    /// asked about it.
    fn mod_named(name: &str) -> Project {
        Project {
            id: format!("../{name}"),
            slug: String::new(),
            ..result(name, ModSource::Modrinth, 0, "")
        }
    }

    #[test]
    fn a_needed_mod_says_how_it_gets_there() {
        let (sodium, api) = (mod_named("Sodium"), mod_named("Fabric API"));
        let off = |item, name: &str| RelatedMod {
            item,
            name: name.into(),
            because_of: vec!["Iris".into()],
        };
        let item = PackItem::Mod {
            source: sodium.source.clone(),
            id: sodium.id.clone(),
        };
        let shown = Plan::new(InstallPlan {
            present: vec![sodium, api],
            turned_on: vec![
                off(item, "Sodium"),
                off(PackItem::File("lib.jar".into()), "Lib"),
            ],
            clashes: vec![Clash {
                name: "Iris".into(),
                with: "OptiFine".into(),
            }],
            missing: vec![Unavailable {
                name: "Indium".into(),
                url: String::new(),
                needed_by: vec!["Iris".into()],
                reason: "noVersion".into(),
            }],
            ..InstallPlan::default()
        });
        let rows: Vec<_> = shown
            .rows
            .iter()
            .map(|row| (row.name.as_str(), &row.comes))
            .collect();
        assert_eq!(
            rows,
            [
                ("Sodium", &Comes::TurnedOn),
                ("Fabric API", &Comes::Here),
                ("Lib", &Comes::TurnedOn),
                ("Indium", &Comes::Missing(t("noVersion"))),
            ]
        );
        assert_eq!(shown.clashes, ["Iris doesn't work together with OptiFine."]);
    }

    #[gpui::test]
    fn what_comes_along_with_a_shader_shows_while_it_goes_into_a_modpack(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let mut glow = mod_named("Glow");
        glow.mod_type = ModType::ShaderPack;
        let (view, mut cx) = test_app::open(dir.path(), cx, |window, cx| {
            ModInstallView::new(opened(glow), window, cx)
        });
        let plan = || {
            Loadable::Ready(Plan {
                downloads: 2,
                rows: vec![Row {
                    name: "Iris".into(),
                    project: Some(mod_named("Iris").into()),
                    comes: Comes::Along(None),
                }],
                optional: vec![mod_named("Zoom").into()],
                ..Plan::default()
            })
        };
        view.update_in(&mut cx, |view, window, cx| {
            let alpha = modpack("Alpha", "1.21.1", ModLoader::Fabric);
            view.packs
                .update(cx, |packs, cx| packs.found(Ok(vec![alpha]), cx));
            offer_offline(view, window, cx);
            pick(view, Place::Modpack("Alpha".into()), window, cx);
            assert!(matches!(view.needed.plan, Loadable::Loading), "asked for");
        });
        // The host has no such modpack, and says so whenever it likes.
        test_app::wait_for(&mut cx, "the host's own plan", test_app::has_answers);
        view.update(&mut cx, |view, cx| {
            view.needed.plan = plan();
            view.needed.extras = vec![mod_named("Zoom").into()];
            assert_eq!(view.request(cx).unwrap().extras.len(), 1);
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("needed-Iris").is_some());

        view.update_in(&mut cx, |view, window, cx| {
            pick(view, Place::Location("minecraft".into()), window, cx);
            view.needed.plan = plan();
            assert!(view.request(cx).unwrap().extras.is_empty());
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("needed-Iris").is_none());
    }

    #[gpui::test]
    fn a_ticked_mod_is_installed_too_unless_it_cannot_be(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (view, mut cx) = test_app::open(dir.path(), cx, |window, cx| {
            ModInstallView::new(opened(mod_named("Iris")), window, cx)
        });
        view.update_in(&mut cx, |view, window, cx| {
            let alpha = modpack("Alpha", "1.21.1", ModLoader::Fabric);
            view.packs
                .update(cx, |packs, cx| packs.found(Ok(vec![alpha]), cx));
            offer_offline(view, window, cx);
            let menu = Arc::new(mod_named("Mod Menu"));
            view.needed.plan = Loadable::Ready(Plan {
                optional: vec![mod_named("Zoom").into(), menu.clone()],
                ..Plan::default()
            });
            view.toggle_extra(&menu, cx);

            let request = view.request(cx).expect("it can be installed");
            let ids: Vec<_> = request
                .wishes()
                .unwrap()
                .into_iter()
                .map(|wish| wish.project.id)
                .collect();
            assert_eq!(ids, ["../Iris", "../Mod Menu"]);
            let names: Vec<_> = view
                .needed
                .suggested()
                .iter()
                .map(|project| project.name.clone())
                .collect();
            assert_eq!(names, ["Mod Menu", "Zoom"], "each keeps its place");
        });
        test_app::wait_for(&mut cx, "the failure", |cx| {
            cx.update(|_, cx| snackbar::text(cx)).is_some()
        });
        view.read_with(&cx, |view, cx| {
            assert!(view.request(cx).unwrap().extras.is_empty());
        });
    }
}
