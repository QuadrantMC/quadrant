//! The menu of where a local modpack runs: the Minecraft folder and every
//! Prism Launcher instance. Picking one applies the modpack there, or takes it
//! away from where it runs. The host lists no instances while the Prism
//! Launcher setting is off, and without instances there is neither the menu
//! nor the "Applied to" line.

use std::collections::HashMap;

use gpui::accesskit::Role;
use gpui::{
    Anchor, AnyElement, App, Context, Div, ElementId, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled, Task,
    Window, div, prelude::FluentBuilder as _, px, rems,
};
#[cfg(feature = "launcher")]
use gpui::{FocusHandle, ScrollHandle};
use gpui_component::{Icon, h_flex, popover::Popover};
#[cfg(feature = "launcher")]
use quadrant_core::launcher::destinations::Destination;
use quadrant_core::{
    content::prism_location_id,
    models::LocalModpack,
    prism::{PrismInstance, PrismSyncPlan},
};
use quadrant_host::QuadrantHost;

use super::list::Shown;
#[cfg(feature = "launcher")]
use crate::instances::Players;
use crate::{
    assets::MdIcon,
    backend::Backend,
    i18n::{t, t_with},
    loadable::Loadable,
    ops::{self, Ended, InFlight, Op as _},
    pages::content_words,
    snackbar::{self, SnackbarKind},
    theme::{self, Colors},
    widgets::{self, Button, Glow},
};

/// One change to one instance. Both carry the modpack whose menu it came
/// from, so only that card's button shows it running.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    Apply { modpack: String, instance: String },
    Detach { modpack: String, instance: String },
}

impl Op {
    /// What picking `instance` in `modpack`'s menu does: unlink it when it
    /// runs this modpack, apply the modpack to it otherwise.
    pub fn toggle(modpack: &str, instance: &PrismInstance) -> Self {
        let (modpack, id) = (modpack.to_string(), instance.id.clone());
        if is_linked(instance, &modpack) {
            Op::Detach {
                modpack,
                instance: id,
            }
        } else {
            Op::Apply {
                modpack,
                instance: id,
            }
        }
    }

    fn modpack(&self) -> &str {
        match self {
            Op::Apply { modpack, .. } | Op::Detach { modpack, .. } => modpack,
        }
    }

    fn instance(&self) -> &str {
        match self {
            Op::Apply { instance, .. } | Op::Detach { instance, .. } => instance,
        }
    }
}

impl ops::Op for Op {
    type Done = ();

    /// An instance runs one modpack, and a modpack's menu is closed while its
    /// button shows a change.
    fn waits_for(&self, running: &Self) -> bool {
        self.instance() == running.instance() || self.modpack() == running.modpack()
    }

    async fn perform(self, host: QuadrantHost) -> anyhow::Result<()> {
        match self {
            Op::Apply { modpack, instance } => {
                host.apply_modpack_to_prism_instance(modpack, instance)
                    .await
            }
            Op::Detach { instance, .. } => host.detach_prism_instance(instance),
        }
    }

    fn ended(&self, result: &Result<(), SharedString>, cx: &mut App) {
        if let (Op::Apply { modpack, instance }, Ok(())) = (self, result) {
            content_words::tell_absent(modpack, prism_location_id(instance), cx);
        }
        let (kind, text) = match (result, self) {
            (Ok(()), Op::Apply { .. }) => (SnackbarKind::Success, t("prismApplySuccess")),
            (Ok(()), Op::Detach { .. }) => (SnackbarKind::Success, t("prismDetachSuccess")),
            (Err(error), _) => (SnackbarKind::Error, error.clone()),
        };
        snackbar::show(cx, kind, text);
    }
}

pub fn is_linked(instance: &PrismInstance, modpack: &str) -> bool {
    instance.applied_modpack.as_deref() == Some(modpack)
}

/// The names of the instances that run `modpack`, if any do.
pub fn running_in(instances: &[PrismInstance], modpack: &str) -> Option<String> {
    let names: Vec<&str> = instances
        .iter()
        .filter(|instance| is_linked(instance, modpack))
        .map(|instance| instance.name.as_str())
        .collect();
    (!names.is_empty()).then(|| names.join(", "))
}

/// An instance's Minecraft version and loader, under its name in the menu.
pub fn summary(instance: &PrismInstance) -> String {
    let version = instance
        .minecraft_version
        .clone()
        .unwrap_or_else(|| t("unknown").to_string());
    format!("{version} | {}", instance.mod_loader)
}

/// What applying would move an unlinked instance to, from the host's plan
/// for it. Nothing for a linked instance, one without a plan, or one already
/// on the modpack's version and loader.
pub fn switch_hint(
    instance: &PrismInstance,
    modpack: &str,
    plans: &[PrismSyncPlan],
) -> Option<SharedString> {
    if is_linked(instance, modpack) {
        return None;
    }
    let plan = plans.iter().find(|plan| plan.instance_id == instance.id)?;
    let parts: Vec<String> = plan
        .minecraft_version
        .iter()
        .cloned()
        .chain(plan.mod_loader.map(|loader| loader.to_string()))
        .collect();
    (!parts.is_empty())
        .then(|| t_with("prismInstanceSwitchHint", &[("target", &parts.join(" · "))]))
}

/// The instances every card's menu offers, and the menu that is open. One
/// per Apply page. They are listed again after each change.
pub struct PrismMenus {
    instances: Loadable<Vec<PrismInstance>>,
    /// By modpack name, asked for when its menu first opens or its button
    /// applies it to one. Applying
    /// changes the instances, so they are forgotten whenever those reload.
    plans: HashMap<String, Loadable<Vec<PrismSyncPlan>>>,
    /// The entry whose menu is open.
    open: Option<Shown>,
    /// Where the game of that entry can go straight into.
    #[cfg(feature = "launcher")]
    destinations: Vec<Destination>,
    #[cfg(feature = "launcher")]
    opening: Task<()>,
    /// Of the menu that is open.
    #[cfg(feature = "launcher")]
    scroll: ScrollHandle,
    /// The row of that menu with the focus.
    #[cfg(feature = "launcher")]
    reached: Option<usize>,
    /// Of the open menu while the launcher is shown. Its items are in it.
    #[cfg(feature = "launcher")]
    pub(super) places: FocusHandle,
    ops: Entity<InFlight<Op>>,
    listing: Task<()>,
    /// Plan requests in flight; a reload drops them with the plans.
    planning: Vec<Task<()>>,
}

impl PrismMenus {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let ops = InFlight::follow(cx);
        cx.subscribe(&ops, |this: &mut Self, _, _: &Ended<Op>, cx| {
            this.refresh(cx)
        })
        .detach();
        // An instance runs a modpack by its name.
        let changes = InFlight::global(cx);
        cx.subscribe(&changes, |this, _, _: &Ended<super::Op>, cx| {
            this.refresh(cx)
        })
        .detach();
        // They are there by the time a menu opens.
        #[cfg(feature = "launcher")]
        Players::global(cx);
        // The host lists none while there is no other launcher.
        #[cfg(feature = "launcher")]
        crate::launcher::observe(cx, Self::refresh);
        let mut menus = Self {
            instances: Loadable::Idle,
            plans: HashMap::new(),
            open: None,
            #[cfg(feature = "launcher")]
            destinations: Vec::new(),
            #[cfg(feature = "launcher")]
            opening: Task::ready(()),
            #[cfg(feature = "launcher")]
            scroll: ScrollHandle::new(),
            #[cfg(feature = "launcher")]
            reached: None,
            #[cfg(feature = "launcher")]
            places: cx.focus_handle(),
            ops,
            listing: Task::ready(()),
            planning: Vec::new(),
        };
        menus.refresh(cx);
        menus
    }

    pub fn instances(&self) -> &[PrismInstance] {
        match &self.instances {
            Loadable::Ready(instances) => instances,
            Loadable::Idle | Loadable::Loading | Loadable::Failed(_) => &[],
        }
    }

    /// Scrolls the open menu to its row `reached`, which got the focus, if it is
    /// another than before.
    #[cfg(feature = "launcher")]
    pub(super) fn follow_focus(&mut self, reached: Option<usize>) {
        if std::mem::replace(&mut self.reached, reached) != reached
            && let Some(row) = reached
        {
            self.scroll.scroll_to_item(row);
        }
    }

    #[cfg(feature = "launcher")]
    pub(super) fn is_open(&self, entry: &Shown) -> bool {
        self.open.as_ref() == Some(entry)
    }

    #[cfg(feature = "launcher")]
    pub fn instance(&self, id: &str) -> Option<&PrismInstance> {
        self.instances().iter().find(|instance| instance.id == id)
    }

    /// Whether an instance that isn't among them is gone.
    #[cfg(feature = "launcher")]
    pub fn is_listed(&self) -> bool {
        !matches!(self.instances, Loadable::Idle | Loadable::Loading)
    }

    /// Lists the instances again. The list only changes outside the folders
    /// Quadrant watches, so the page calls this when it reloads its modpacks.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.instances.reload();
        self.plans.clear();
        self.planning.clear();
        let task = Backend::global(cx).run(cx, |host| async move { host.get_prism_instances() });
        self.listing = cx.spawn(async move |this, cx| {
            let result = task.await;
            if let Err(error) = &result {
                // Never keep offering instances the host can no longer list.
                log::warn!("Listing Prism Launcher instances failed: {error:#}");
            }
            let _ = this.update(cx, |this, cx| {
                this.instances = Loadable::from_result(result);
                if let Some(Shown::Local(modpack)) = this.open.clone() {
                    this.load_plans(modpack, cx);
                }
                cx.notify();
            });
        });
    }

    /// What applying `modpack` changes in the instances, as far as it is known.
    pub(super) fn plans_for(&self, modpack: &str) -> &[PrismSyncPlan] {
        match self.plans.get(modpack) {
            Some(Loadable::Ready(plans)) => plans,
            Some(Loadable::Idle | Loadable::Loading | Loadable::Failed(_)) | None => &[],
        }
    }

    /// Finds out what applying `modpack` changes, unless that has been tried.
    #[cfg(feature = "launcher")]
    pub(super) fn plan(&mut self, modpack: &str, cx: &mut Context<Self>) {
        if !self.plans.contains_key(modpack) {
            self.load_plans(modpack.to_string(), cx);
        }
    }

    fn load_plans(&mut self, modpack: String, cx: &mut Context<Self>) {
        self.plans.insert(modpack.clone(), Loadable::Loading);
        let task = Backend::global(cx).run(cx, {
            let modpack = modpack.clone();
            move |host| async move { host.get_prism_sync_plans(modpack).await }
        });
        self.planning.push(cx.spawn(async move |this, cx| {
            let result = task.await;
            if let Err(error) = &result {
                // The hint is an extra; losing it must not cost the menu.
                log::warn!("Planning Prism Launcher changes for \"{modpack}\" failed: {error:#}");
            }
            let _ = this.update(cx, |this, cx| {
                this.plans.insert(modpack, Loadable::from_result(result));
                cx.notify();
            });
        }));
    }

    #[cfg(feature = "launcher")]
    pub(super) fn destinations(&self) -> &[Destination] {
        &self.destinations
    }

    #[cfg(feature = "launcher")]
    pub(super) fn scroll(&self) -> &ScrollHandle {
        &self.scroll
    }

    /// Opens the menu of this entry, or closes the open one with `None`. The
    /// launcher's has everything in it before it opens, since nothing may move
    /// under the pointer.
    pub fn set_open(&mut self, entry: Option<Shown>, cx: &mut Context<Self>) {
        #[cfg(feature = "launcher")]
        {
            self.opening = Task::ready(());
            if let Some(entry) = &entry
                && let Some(reading) = super::starts::destinations(entry, cx)
            {
                let entry = entry.clone();
                self.opening = cx.spawn(async move |this, cx| {
                    let destinations = reading.await;
                    let _ = this.update(cx, |this, cx| {
                        this.destinations = destinations;
                        this.open(Some(entry), cx);
                    });
                });
                return;
            }
            self.destinations.clear();
        }
        self.open(entry, cx);
    }

    /// Opens the arrow's menu of this entry as if its game could go to
    /// `destinations`.
    #[cfg(all(feature = "launcher", feature = "screenshot"))]
    pub fn preview(
        &mut self,
        entry: Shown,
        destinations: Vec<Destination>,
        cx: &mut Context<Self>,
    ) {
        self.opening = Task::ready(());
        self.destinations = destinations;
        self.open(Some(entry), cx);
    }

    fn open(&mut self, entry: Option<Shown>, cx: &mut Context<Self>) {
        if let Some(Shown::Local(modpack)) = &entry
            && !self.plans.contains_key(modpack)
        {
            self.load_plans(modpack.clone(), cx);
        }
        #[cfg(feature = "launcher")]
        if entry.is_some() {
            self.scroll = ScrollHandle::new();
        }
        self.open = entry;
        cx.notify();
    }

    fn pick<O: ops::Op>(&mut self, op: O, cx: &mut Context<Self>) {
        self.set_open(None, cx);
        InFlight::start(op, cx);
    }

    /// The names of the instances that run `modpack`, if any do.
    pub fn running(&self, modpack: &str) -> Option<String> {
        running_in(self.instances(), modpack)
    }

    /// "Applied to Prism Launcher: ..." with the instances that run `modpack`.
    pub fn applied_line(&self, modpack: &str) -> Option<SharedString> {
        let instances = self.running(modpack)?;
        Some(t_with("prismAppliedTo", &[("instances", &instances)]))
    }

    /// `button` with `modpack`'s menu, which opens from its corner `anchor`.
    pub fn menu(
        this: &Entity<Self>,
        modpack: &LocalModpack,
        button: Button,
        anchor: Anchor,
        cx: &App,
    ) -> Option<AnyElement> {
        if this.read(cx).instances().is_empty() {
            return None;
        }
        let content = {
            let (this, name, applied) = (this.clone(), modpack.name.clone(), modpack.is_applied);
            move |_: &mut Window, cx: &mut App| render_items(&this, &name, applied, cx)
        };
        let shown = Shown::Local(modpack.name.clone());
        Some(Self::popover(this, shown, button, anchor, content, cx))
    }

    /// `button` with the menu of this entry, whose items are `content`.
    pub(super) fn popover<E: IntoElement>(
        this: &Entity<Self>,
        entry: Shown,
        button: Button,
        anchor: Anchor,
        content: impl Fn(&mut Window, &mut App) -> E + 'static,
        cx: &App,
    ) -> AnyElement {
        let menus = this.read(cx);
        let open = menus.open.as_ref() == Some(&entry);
        let running_here = matches!(&entry, Shown::Local(modpack)
            if menus.ops.read(cx).any(|op| op.modpack() == modpack));
        let button = button.loading(running_here);
        let id = SharedString::from(format!("prism-menu:{entry:?}"));
        let on_open_change = {
            let this = this.clone();
            move |open: &bool, _: &mut Window, cx: &mut App| {
                let entry = open.then(|| entry.clone());
                this.update(cx, |menus, cx| menus.set_open(entry, cx));
            }
        };
        let popover = Popover::new(id)
            .anchor(anchor)
            .offset(px(8.))
            .open(open)
            .on_open_change(on_open_change)
            .trigger(button)
            .content(move |_: &mut _, window: &mut Window, cx: &mut Context<_>| {
                content(window, cx)
            });
        menu_panel(popover).into_any_element()
    }
}

/// The floating panel of the menu: a `p-2` bold slate-800 panel with the card
/// radius, at most `max-w-80` wide.
fn menu_panel<E: Styled>(panel: E) -> E {
    panel
        .p_2()
        .max_w(rems(20.))
        .rounded(theme::radius_card())
        .bg(theme::palette().surface)
        .font_weight(FontWeight::BOLD)
}

/// One entry of such a panel: slate-700 under the pointer, half transparent
/// while disabled. The layout inside is the caller's.
pub(super) fn menu_item(id: impl Into<ElementId>, disabled: bool) -> Glow {
    let p = theme::palette();
    let item = div()
        .id(id)
        .role(Role::MenuItem)
        .w_full()
        .px_4()
        .py_2()
        .rounded(theme::radius_card())
        .map(|this| {
            if disabled {
                this.opacity(0.5)
            } else {
                this.tab_index(0)
                    .cursor_pointer()
                    .focus_visible(|style| style.bg(p.control))
            }
        });
    widgets::glow(item, Colors::new(p.control.alpha(0.), p.control, p.text)).still(disabled)
}

fn element_id(kind: &str, modpack: &str) -> ElementId {
    ElementId::Name(format!("{kind}:{modpack}").into())
}

fn render_items(
    this: &Entity<PrismMenus>,
    modpack: &str,
    applied: bool,
    cx: &App,
) -> impl IntoElement + use<> {
    let menus = this.read(cx);
    let plans = menus.plans_for(modpack);
    let ops = menus.ops.read(cx);
    let minecraft = {
        let op = match applied {
            true => super::Op::Clear,
            false => super::Op::Apply(modpack.to_string()),
        };
        let busy = InFlight::<super::Op>::is_any(cx, |running| op.waits_for(running));
        let this = this.clone();
        menu_item("minecraft-folder", busy)
            .debug_selector(|| "minecraft-folder".into())
            .aria_label(t("installedContentMinecraft"))
            .when(!busy, |item| {
                item.on_click(move |_, _, cx| {
                    this.update(cx, |menus, cx| menus.pick(op.clone(), cx))
                })
            })
            .child(place(t("installedContentMinecraft"), applied))
    };
    let items: Vec<_> = menus
        .instances()
        .iter()
        .map(|instance| {
            let op = Op::toggle(modpack, instance);
            let busy = ops.waits(&op);
            let this = this.clone();
            menu_item(element_id("prism-instance", &instance.id), busy)
                .aria_label(instance.name.clone())
                .flex()
                .flex_col()
                .items_start()
                .when(!busy, |item| {
                    item.on_click(move |_, _, cx| {
                        this.update(cx, |menus, cx| menus.pick(op.clone(), cx))
                    })
                })
                .child(place(
                    instance.name.clone().into(),
                    is_linked(instance, modpack),
                ))
                .child(muted(summary(instance)))
                .children(switch_hint(instance, modpack, plans).map(muted))
        })
        .collect();
    div()
        .id("prism-instances")
        .flex()
        .flex_col()
        .max_h(rems(20.))
        .overflow_y_scroll()
        .child(minecraft)
        .children(items)
}

/// Where a modpack can run, ticked while it does.
pub(super) fn place(name: SharedString, runs: bool) -> Div {
    h_flex()
        .w_full()
        .gap_2()
        .items_center()
        .child(div().flex_1().min_w_0().child(name))
        .when(runs, |row| {
            row.child(Icon::new(MdIcon::Check).size_5().ml_auto().flex_none())
        })
}

fn muted(text: impl Into<SharedString>) -> impl IntoElement {
    div()
        .text_color(theme::palette().text_muted)
        .child(text.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_app;
    use quadrant_core::models::ModLoader;

    fn instance(id: &str, version: Option<&str>, applied: Option<&str>) -> PrismInstance {
        PrismInstance {
            id: id.into(),
            name: format!("{id} instance"),
            minecraft_version: version.map(Into::into),
            mod_loader: ModLoader::Unknown,
            mod_loader_version: None,
            applied_modpack: applied.map(Into::into),
        }
    }

    fn plan(id: &str, version: Option<&str>, loader: Option<ModLoader>) -> PrismSyncPlan {
        PrismSyncPlan {
            instance_id: id.into(),
            minecraft_version: version.map(Into::into),
            mod_loader: loader,
        }
    }

    #[test]
    fn the_card_names_the_instances_running_its_modpack() {
        let instances = [
            instance("a", None, Some("Alpha")),
            instance("b", None, Some("Beta")),
            instance("c", None, Some("Alpha")),
        ];
        assert_eq!(
            running_in(&instances, "Alpha").unwrap(),
            "a instance, c instance"
        );
        assert_eq!(running_in(&instances, "Gamma"), None);
    }

    #[test]
    fn picking_a_linked_instance_unlinks_it() {
        let linked = instance("a", None, Some("Alpha"));
        let elsewhere = instance("b", None, Some("Beta"));
        assert_eq!(
            Op::toggle("Alpha", &linked),
            Op::Detach {
                modpack: "Alpha".into(),
                instance: "a".into()
            }
        );
        assert_eq!(
            Op::toggle("Alpha", &elsewhere),
            Op::Apply {
                modpack: "Alpha".into(),
                instance: "b".into()
            }
        );
    }

    #[test]
    fn a_change_waits_only_for_its_instance_and_its_modpack() {
        let apply = |modpack: &str, instance: &str| Op::Apply {
            modpack: modpack.into(),
            instance: instance.into(),
        };
        let running = apply("Alpha", "a");
        assert!(apply("Beta", "a").waits_for(&running));
        assert!(apply("Alpha", "b").waits_for(&running));
        assert!(!apply("Beta", "b").waits_for(&running));
    }

    #[test]
    fn the_summary_says_unknown_for_a_missing_version() {
        let mut fabric = instance("a", Some("1.21.1"), None);
        fabric.mod_loader = ModLoader::Fabric;
        assert_eq!(summary(&fabric), "1.21.1 | Fabric");
        assert_eq!(summary(&instance("b", None, None)), "Unknown | Unknown");
    }

    #[test]
    fn the_hint_names_what_applying_would_switch() {
        let plans = [
            plan("a", Some("1.20.1"), Some(ModLoader::Forge)),
            plan("b", None, Some(ModLoader::Fabric)),
            plan("c", None, None),
        ];
        let hint = |instance: &PrismInstance| switch_hint(instance, "Alpha", &plans);
        assert_eq!(
            hint(&instance("a", None, None)).unwrap(),
            "Will be switched to 1.20.1 · Forge"
        );
        assert_eq!(
            hint(&instance("b", None, None)).unwrap(),
            "Will be switched to Fabric"
        );
        assert_eq!(hint(&instance("c", None, None)), None, "nothing to switch");
        assert_eq!(hint(&instance("d", None, None)), None, "no plan");
        assert_eq!(
            hint(&instance("a", None, Some("Alpha"))),
            None,
            "already linked"
        );
    }

    /// Applies a modpack to a throwaway Prism Launcher instance and unlinks
    /// it again through the host calls the menu makes. The instance already
    /// runs the modpack's loader, so applying never asks Prism's metadata
    /// server for a loader build.
    #[test]
    fn ops_link_and_unlink_an_instance() {
        let temp = tempfile::tempdir().unwrap();
        let mc = temp.path().join("mc");
        // Never the real Prism Launcher folder.
        let prism = temp.path().join("prism");
        let fabric = r#"{"uid":"net.minecraft","version":"1.21.1"},{"uid":"net.fabricmc.fabric-loader","version":"0.16.5"}"#;
        let survival = test_app::write_instance(&prism, "survival", fabric);
        std::fs::create_dir_all(survival.join("minecraft/mods")).unwrap();
        std::fs::write(survival.join("minecraft/mods/own.jar"), "own").unwrap();
        test_app::write_instance(
            &prism,
            "old",
            r#"{"uid":"net.minecraft","version":"1.20.1"}"#,
        );
        let mut options =
            quadrant_host::QuadrantHostOptions::new(temp.path().join("data"), "", "", "");
        options.mc_folder = Some(mc.clone());
        options.keyring_service_name = "quadrant-gpui-tests".into();
        let host = QuadrantHost::new(options).unwrap();
        host.set_config_value("prismLauncherFolder", prism.to_string_lossy().into())
            .unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime
            .block_on(host.create_modpack("Alpha".into(), "1.21.1".into(), ModLoader::Fabric))
            .unwrap();
        let run = |op: Op| runtime.block_on(op.perform(host.clone()));
        let apply = Op::Apply {
            modpack: "Alpha".into(),
            instance: "survival".into(),
        };

        host.set_config_value("prismLauncher", false.into())
            .unwrap();
        assert!(
            host.get_prism_instances().unwrap().is_empty(),
            "off with the setting off"
        );
        assert!(run(apply.clone()).is_err(), "refused with the setting off");
        host.set_config_value("prismLauncher", true.into()).unwrap();

        let plans = runtime
            .block_on(host.get_prism_sync_plans("Alpha".into()))
            .unwrap();
        let hints: Vec<_> = host
            .get_prism_instances()
            .unwrap()
            .iter()
            .map(|instance| switch_hint(instance, "Alpha", &plans))
            .collect();
        assert_eq!(
            hints,
            [Some("Will be switched to 1.21.1 · Fabric".into()), None],
            "old needs both, survival is already on 1.21.1 Fabric"
        );

        run(apply).unwrap();
        let instances = host.get_prism_instances().unwrap();
        assert_eq!(running_in(&instances, "Alpha").unwrap(), "survival");
        let mods = survival.join("minecraft/mods");
        assert_eq!(
            std::fs::read_link(&mods).unwrap(),
            mc.join("modpacks").join("Alpha")
        );

        let survival_instance = instances.iter().find(|each| each.id == "survival").unwrap();
        run(Op::toggle("Alpha", survival_instance)).unwrap();
        assert_eq!(
            running_in(&host.get_prism_instances().unwrap(), "Alpha"),
            None
        );
        assert!(!mods.is_symlink());
        assert!(mods.join("own.jar").is_file(), "its own mods come back");
    }
}
