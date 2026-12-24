//! The copy and delete buttons of the Installed content page.

use std::time::Duration;

use gpui::{
    Anchor, App, Context, ElementId, Entity, IntoElement, SharedString, Task, Window,
    prelude::FluentBuilder as _,
};
use gpui_component::{
    Disableable as _, Icon,
    button::Button,
    menu::{DropdownMenu as _, PopupMenuItem},
};

use super::{
    InstalledContentPage,
    model::{Content, Control, Labels, SectionRef},
    op::Op,
};
use crate::{
    assets::MdIcon,
    i18n::t_with,
    ops::{InFlight, op_button},
    theme::Tone,
    widgets::{self, Round},
};

/// How long an armed delete waits for its confirming click.
const ARM_TIMEOUT: Duration = Duration::from_secs(4);

/// Which copies and deletes run, and which delete was asked for once.
pub struct Actions {
    ops: Entity<InFlight<Op>>,
    /// The delete control waiting for its confirming click.
    armed: Option<Control>,
    disarm: Task<()>,
}

impl Actions {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            ops: InFlight::follow(cx),
            armed: None,
            disarm: Task::ready(()),
        }
    }

    /// Whether what `control` starts has to wait for a running op.
    fn waits(&self, control: &Control, content: &Content, cx: &App) -> bool {
        let ops = self.ops.read(cx);
        let held = |section: &SectionRef| ops.any(|op| op.sections().contains(section));
        match control {
            Control::File(section, _) | Control::CopyAll(section) => held(section),
            Control::Selection => content
                .selection
                .groups()
                .iter()
                .any(|group| held(&group.section)),
        }
    }

    fn run(&mut self, op: Op, cx: &mut Context<Self>) {
        if !op.groups().is_empty() {
            self.armed = None;
            InFlight::start(op, cx);
            cx.notify();
        }
    }

    /// Arms the control `delete` comes from, or runs it when it is already
    /// armed.
    fn ask_delete(&mut self, delete: Op, _: &mut Window, cx: &mut Context<Self>) {
        if self.armed.as_ref() == Some(delete.control()) {
            return self.run(delete, cx);
        }
        self.armed = Some(delete.control().clone());
        self.disarm = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ARM_TIMEOUT).await;
            let _ = this.update(cx, |this, cx| {
                this.armed = None;
                cx.notify();
            });
        });
        cx.notify();
    }

    /// A "copy to…" button with a menu of the targets, which are worked out
    /// from `page` as it opens. Unless the button is for a single file, each
    /// entry counts what would be copied there.
    pub fn copy_menu(
        &self,
        control: Control,
        content: &Content,
        page: Entity<InstalledContentPage>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let copying = self
            .ops
            .read(cx)
            .any(|op| matches!(op, Op::Copy { control: running, .. } if *running == control));
        let button = labelled(
            control.id("copy"),
            Tone::Control,
            control.copy_labels(content),
            MdIcon::ContentCopy,
            cx,
        )
        .loading(copying)
        .disabled(self.waits(&control, content, cx));
        let actions = cx.entity();
        button.dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, cx| {
            for target in page.read(cx).content.copy_targets(&control) {
                let count = target.count();
                let text: SharedString = match control {
                    Control::File(..) => target.title.clone(),
                    Control::CopyAll(_) | Control::Selection => t_with(
                        "installedContentCopyMissing",
                        &[("name", &target.title), ("missing", &count.to_string())],
                    ),
                };
                let op = Op::Copy {
                    control: control.clone(),
                    to: target.location,
                    to_title: target.title,
                    groups: target.groups,
                };
                let waits = actions.read(cx).ops.read(cx).waits(&op);
                let actions = actions.clone();
                menu = menu.item(
                    PopupMenuItem::new(text)
                        .disabled(count == 0 || waits)
                        .when(count == 0, |item| item.icon(Icon::new(MdIcon::Check)))
                        .on_click(move |_, _, cx| {
                            actions.update(cx, |actions, cx| actions.run(op.clone(), cx))
                        }),
                );
            }
            menu
        })
    }

    /// The delete button, which asks for a second click.
    pub fn delete_button(
        &self,
        control: Control,
        content: &Content,
        cx: &mut Context<Self>,
    ) -> Button {
        let armed = self.armed.as_ref() == Some(&control);
        let tone = if armed {
            Tone::Danger
        } else {
            Tone::Destructive
        };
        let labels = control.delete_labels(armed, content);
        let button = labelled(control.id("delete"), tone, labels, MdIcon::Delete, cx)
            .disabled(self.waits(&control, content, cx));
        let groups = content.files_of(&control);
        op_button(button, Op::Delete { control, groups }, Self::ask_delete, cx)
    }
}

fn labelled(id: ElementId, tone: Tone, labels: Labels, icon: MdIcon, cx: &App) -> Button {
    match labels.text {
        Some(text) => widgets::small_pill_button(id, tone, text, Some(icon), cx),
        None => widgets::round_button(id, tone, icon, Round::Toolbar, cx),
    }
    .tooltip(labels.title.clone())
    .accessibility_label(labels.title)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{loadable::Loadable, pages::installed_content::model::SectionFiles, test_app};
    use gpui::TestAppContext;
    use quadrant_core::mc_mod::ModType;

    #[gpui::test]
    fn a_delete_waits_for_a_second_click_in_time(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let packs = dir.path().join("mc/resourcepacks");
        std::fs::create_dir_all(&packs).unwrap();
        let pack = packs.join("a.zip");
        std::fs::write(&pack, "a").unwrap();
        let (page, mut cx) = test_app::open(dir.path(), cx, |_, cx| InstalledContentPage::new(cx));
        test_app::wait_for(&mut cx, "the listing", |cx| {
            page.read_with(cx, |page, _| {
                matches!(page.content.locations, Loadable::Ready(_))
            })
        });
        let section = SectionFiles::of("minecraft", ModType::ResourcePack, &[]).section;
        page.update(&mut cx, |page, _| page.content.select_all(&section));
        let actions = page.read_with(&cx, |page, _| page.actions.clone());
        let click = |cx: &mut gpui::VisualTestContext| {
            let delete = Op::Delete {
                control: Control::Selection,
                groups: page.read_with(cx, |page, _| page.content.files_of(&Control::Selection)),
            };
            actions.update_in(cx, |actions, window, cx| {
                actions.ask_delete(delete, window, cx)
            });
            cx.run_until_parked();
        };
        let armed = |cx: &gpui::VisualTestContext| {
            actions.read_with(cx, |actions, _| actions.armed.is_some())
        };

        click(&mut cx);
        assert!(armed(&cx));
        cx.executor().advance_clock(ARM_TIMEOUT);
        cx.run_until_parked();
        assert!(!armed(&cx), "it was left alone for too long");

        click(&mut cx);
        assert!(pack.exists(), "the first click only arms it");
        click(&mut cx);
        assert!(!armed(&cx));
        test_app::wait_for(&mut cx, "the delete and the new listing", |cx| {
            !pack.exists() && page.read_with(cx, |page, _| page.content.selection.is_empty())
        });
    }
}
