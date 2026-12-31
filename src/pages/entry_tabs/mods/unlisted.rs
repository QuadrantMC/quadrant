//! The files of a modpack that nobody listed: finding out what they are, and the
//! way to upload the jars among them.

use futures::{StreamExt as _, stream};
use gpui::{
    Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, Styled as _, Task, div, prelude::FluentBuilder as _,
};
use gpui_component::{Icon, h_flex};
use quadrant_core::{
    models::{LocalModpack, ModSource, ModType},
    modpacks::items::PackItem,
};
use quadrant_host::QuadrantHost;

use super::{ModsTab, rows::ModRow};
use crate::{
    assets::MdIcon,
    backend::Backend,
    i18n::{describe, t},
    installs::ModOp,
    mod_catalog::CONCURRENCY,
    ops,
    pages::mod_ui::source_label,
    snackbar::{self, SnackbarKind},
    theme::{self, Tone},
    widgets,
};

/// What a file is, as one site has it.
#[derive(Clone, Debug)]
pub(super) struct Proposal {
    pub file_name: String,
    pub name: SharedString,
    pub source: ModSource,
    pub mod_type: ModType,
    pub id: String,
    pub download_url: String,
}

#[derive(Default)]
pub(super) struct Unlisted {
    pub proposals: Vec<Proposal>,
    looking: Option<Task<()>>,
}

impl Unlisted {
    fn of<'a>(&'a self, row: &'a ModRow) -> impl Iterator<Item = &'a Proposal> {
        self.proposals.iter().filter(|proposal| match &row.item {
            PackItem::File(name) => proposal.file_name == *name,
            PackItem::Mod { .. } => false,
        })
    }

    /// Drops what was said of jars that `pack` lists or hasn't anymore.
    pub fn keep_there(&mut self, pack: &LocalModpack) {
        let there = |name: &String| pack.unlisted.iter().any(|jar| jar.name == *name);
        self.proposals.retain(|it| there(&it.file_name));
    }

    /// The jar that was registered is known now.
    pub fn settle(&mut self, op: &ModOp) {
        if let ModOp::Register { id, .. } = op {
            self.proposals.retain(|proposal| proposal.id != *id);
        }
    }
}

/// The mods that the unknown jars of `modpack` are, by what both sites know.
async fn identify(host: QuadrantHost, modpack: String) -> anyhow::Result<Vec<Proposal>> {
    let found = host.identify_modpack(modpack).await?;
    let proposals: Vec<_> = found
        .into_iter()
        .map(|found| async move {
            let entry = found.installed_mod;
            let project = entry.source.provider().ok()?.project(&entry.id).await;
            Some(Proposal {
                file_name: found.file_name,
                name: project.ok()?.name.into(),
                mod_type: entry.content_type(),
                source: entry.source,
                id: entry.id,
                download_url: entry.download_url,
            })
        })
        .collect();
    let proposals: Vec<_> = stream::iter(proposals)
        .buffered(CONCURRENCY)
        .collect()
        .await;
    Ok(proposals.into_iter().flatten().collect())
}

impl ModsTab {
    pub(super) fn identify(&mut self, cx: &mut Context<Self>) {
        let name = self.name.clone();
        let task = Backend::global(cx).run(cx, |host| identify(host, name));
        self.unlisted.looking = Some(cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = this.update(cx, |this, cx| {
                this.unlisted.looking = None;
                match found {
                    Ok(found) => {
                        if found.is_empty() {
                            snackbar::show(cx, SnackbarKind::Neutral, t("nothingIdentified"));
                        }
                        this.unlisted.proposals = found;
                    }
                    Err(error) => snackbar::show(cx, SnackbarKind::Error, describe(error)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn render_unlisted_head(&self, cx: &mut Context<Self>) -> Div {
        let changeable = self.is_changeable();
        let small = |name: &'static str, label: &str, icon, cx: &mut Context<Self>| {
            widgets::small_pill_button(name, Tone::Control, t(label), None, cx)
                .debug_selector(move || name.into())
                .icon(Icon::new(icon).size_4())
        };
        let identify = small("identify", "identify", MdIcon::Search, cx)
            .loading(self.unlisted.looking.is_some())
            .on_click(cx.listener(|this, _, _, cx| this.identify(cx)));
        let upload = self.offers_uploads(cx).then(|| {
            small("upload-unknown", "uploadFile", MdIcon::CloudUpload, cx)
                .on_click(cx.listener(|this, _, _, cx| this.open_uploads(cx)))
        });
        h_flex()
            .debug_selector(|| "unlisted-head".into())
            .flex_wrap()
            .gap_2()
            .pl_2()
            .pt_2()
            .pb_1()
            .child(
                div()
                    .mr_auto()
                    .font_weight(FontWeight::EXTRA_BOLD)
                    .text_color(theme::palette().text_soft)
                    .child(t(if self.has_packs() {
                        "unknownFiles"
                    } else {
                        "unknownMods"
                    })),
            )
            .when(changeable, |this| this.child(identify).children(upload))
    }

    /// The name of the mod that the jar of `row` turned out to be.
    pub(super) fn proposed_name(&self, row: &ModRow) -> Option<SharedString> {
        let mut proposals = self.unlisted.of(row);
        proposals.next().map(|proposal| proposal.name.clone())
    }

    /// A button for each site that has the jar of `row`, to take it from there.
    pub(super) fn render_proposals(
        &self,
        row: &ModRow,
        cx: &mut Context<Self>,
    ) -> Vec<impl IntoElement + use<>> {
        let proposals: Vec<_> = self.unlisted.of(row).cloned().collect();
        proposals
            .into_iter()
            .map(|proposal| {
                let site = source_label(&proposal.source);
                let id: SharedString = format!("take-{site}-{}", proposal.file_name).into();
                let selector = id.clone();
                let button = widgets::small_pill_button(id, Tone::Primary, site, None, cx)
                    .debug_selector(move || selector.to_string())
                    .tooltip(t(match row.kind {
                        None => "identifyFrom",
                        Some(_) => "identifyFileFrom",
                    }));
                let op = ModOp::Register {
                    modpack: self.name.clone(),
                    id: proposal.id,
                    source: proposal.source,
                    mod_type: proposal.mod_type,
                    download_url: proposal.download_url,
                };
                ops::op_button(button, op, ops::start, cx)
            })
            .collect()
    }
}
