//! The Java the game runs with: Quadrant's own, or one that is there already.

use gpui::{
    Context, Div, Entity, InteractiveElement as _, ParentElement as _, PathPromptOptions,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    prelude::FluentBuilder as _, rems,
};
use gpui_component::{h_flex, input::InputState, v_flex};
use quadrant_core::{
    launcher::{
        java::{self, Java},
        platform::Platform,
    },
    models::{JavaChoice, JavaVendor},
};

use super::{OptionsForm, input, show};
use crate::{
    assets::MdIcon,
    backend::Backend,
    i18n::{t, t_with},
    instances::{self, Group},
    loadable::Loadable,
    pages::{dialog_choice, instances::ui},
    theme::Tone,
    widgets::{self, Choice, Picker},
};

/// The Javas there are to choose from.
#[derive(Default)]
struct Javas {
    /// The major versions that Quadrant can install, by who builds them.
    available: Vec<(JavaVendor, Vec<u32>)>,
    installed: Vec<Java>,
}

pub struct JavaFields {
    javas: Loadable<Javas>,
    choice: Picker<JavaChoice>,
    path: Entity<InputState>,
    /// A path of one's own is wanted, though none may be typed yet.
    by_path: bool,
    /// What came of trying the Java at the path.
    checked: Loadable<Java>,
    _events: Subscription,
}

/// Stands for any path in the picker, which has a field of its own.
fn own_path() -> JavaChoice {
    JavaChoice::Path {
        path: String::new(),
    }
}

impl JavaFields {
    pub fn new(window: &mut Window, cx: &mut Context<OptionsForm>) -> Self {
        let form = cx.weak_entity();
        let choice = Picker::new(
            Vec::new(),
            &JavaChoice::Automatic,
            move |java, cx| {
                let _ = form.update(cx, |form, cx| form.java_picked(java, cx));
            },
            window,
            cx,
        );
        let (path, _events) = input(OptionsForm::java_path_edited, window, cx);
        Self {
            javas: Loadable::Idle,
            choice,
            path,
            by_path: false,
            checked: Loadable::Idle,
            _events,
        }
    }
}

/// "Java 21, Azul Zulu"
pub(super) fn managed(vendor: JavaVendor, major: u32) -> SharedString {
    format!("Java {major}, {}", vendor.name()).into()
}

/// "Java 21.0.5, Eclipse Adoptium"
fn described(java: &Java) -> SharedString {
    let version = &java.version;
    match &java.vendor {
        Some(vendor) => format!("Java {version}, {vendor}").into(),
        None => format!("Java {version}").into(),
    }
}

impl OptionsForm {
    pub(super) fn fill_java(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.java.by_path = false;
        if let Some(JavaChoice::Path { path }) = &self.own.java {
            show(&self.java.path, path, window, cx);
            self.java.by_path = true;
        }
    }

    /// Looks for Javas when they are first needed. Without a connection those
    /// on this computer are still there to choose.
    fn find_javas(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.java.javas, Loadable::Idle) {
            return;
        }
        self.java.javas = Loadable::Loading;
        let task = Backend::global(cx).run(cx, |host| async move {
            let shared = host.launcher().shared().clone();
            let available = java::available(&shared, Platform::current()).await;
            let installed = tokio::task::spawn_blocking(java::find_installed).await?;
            Ok(Javas {
                available,
                installed,
            })
        });
        cx.spawn(async move |form, cx| {
            let javas = task.await;
            let _ = form.update(cx, |form, cx| {
                form.java.javas = Loadable::from_result(javas);
                cx.notify();
            });
        })
        .detach();
    }

    fn java_picked(&mut self, java: JavaChoice, cx: &mut Context<Self>) {
        self.java.checked = Loadable::Idle;
        self.java.by_path = matches!(java, JavaChoice::Path { .. });
        if java == own_path() {
            // What was typed before is chosen again.
            self.java_path_edited(cx);
        } else {
            self.change(Group::Java, |options| options.java = Some(java), cx);
        }
    }

    fn java_path_edited(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        self.java.checked = Loadable::Idle;
        let path = self.java.path.read(cx).value().trim().to_string();
        if self.java.by_path && self.has_own(Group::Java) && !path.is_empty() {
            let java = Some(JavaChoice::Path { path });
            self.change(Group::Java, |options| options.java = java, cx);
        }
    }

    fn check_java(&mut self, cx: &mut Context<Self>) {
        let path = self.java.path.read(cx).value().trim().to_string();
        self.java.checked = Loadable::Loading;
        let typed = path.clone();
        let task = Backend::global(cx).run(cx, |_| async move { java::check(path.as_ref()).await });
        cx.spawn(async move |form, cx| {
            let checked = task.await;
            let _ = form.update(cx, |form, cx| {
                if form.java.path.read(cx).value().trim() == typed {
                    form.java.checked = Loadable::from_result(checked);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn browse_java(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t("javaPath")),
        });
        cx.spawn_in(window, async move |form, cx| {
            let chosen = dialog_choice(chosen.await);
            let _ = form.update_in(cx, |form, window, cx| match chosen {
                Ok(Some(paths)) => {
                    if let Some(path) = paths.first() {
                        show(&form.java.path, &path.to_string_lossy(), window, cx);
                        form.java_path_edited(cx);
                        form.check_java(cx);
                    }
                }
                Ok(None) => {}
                Err(error) => instances::fail(error, cx),
            });
        })
        .detach();
    }

    pub(super) fn render_java(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        self.find_javas(cx);
        let own = self.own.java.clone().unwrap_or_default();
        let mut choices = vec![Choice::translated("javaAutomatic", JavaChoice::Automatic)];
        let mut builds = Vec::new();
        if let Loadable::Ready(javas) = &self.java.javas {
            for (vendor, majors) in &javas.available {
                builds.extend(majors.iter().map(|major| (*vendor, *major)));
            }
        }
        if let JavaChoice::Managed { vendor, major } = own
            && !builds.contains(&(vendor, major))
        {
            builds.push((vendor, major));
        }
        choices.extend(builds.into_iter().map(|(vendor, major)| {
            Choice::new(
                managed(vendor, major),
                JavaChoice::Managed { vendor, major },
            )
        }));
        choices.push(Choice::translated("javaOwnPath", own_path()));
        let shown = if self.java.by_path { own_path() } else { own };
        self.java.choice.offer(choices, &shown, window, cx);

        let picker = self.java.choice.field();
        let hint = match (&shown, self.java.by_path) {
            (_, true) => "javaOwnPathHint",
            (JavaChoice::Automatic, _) => "javaAutomaticHint",
            (
                JavaChoice::Managed {
                    vendor: JavaVendor::Semeru,
                    ..
                },
                _,
            ) => "javaSemeruHint",
            _ => "javaManagedHint",
        };
        v_flex()
            .gap_4()
            .child(picker.debug_selector(|| "java-choice".into()))
            .child(ui::hint(t(hint)))
            .when(self.java.by_path, |this| this.child(self.render_path(cx)))
    }

    fn render_path(&self, cx: &mut Context<Self>) -> Div {
        let typed = self.java.path.read(cx).value();
        let is_checking = matches!(self.java.checked, Loadable::Loading);
        let buttons = h_flex()
            .flex_wrap()
            .gap_2()
            .child(
                widgets::small_pill_button(
                    "browse-java",
                    Tone::Control,
                    t("browse"),
                    Some(MdIcon::Folder),
                    cx,
                )
                .on_click(cx.listener(|this, _, window, cx| this.browse_java(window, cx))),
            )
            .child(
                widgets::small_pill_button("check-java", Tone::Control, t("checkJava"), None, cx)
                    .debug_selector(|| "check-java".into())
                    .loading(is_checking)
                    .map(widgets::disabled_when(typed.trim().is_empty()))
                    .on_click(cx.listener(|this, _, _, cx| this.check_java(cx))),
            );
        let checked = match &self.java.checked {
            Loadable::Idle | Loadable::Loading => None,
            Loadable::Ready(java) => {
                let java = described(java);
                Some(ui::hint(t_with("javaWorks", &[("java", &java)])))
            }
            Loadable::Failed(error) => Some(ui::problem(error.clone())),
        };
        let found = match &self.java.javas {
            Loadable::Ready(javas) => javas.installed.as_slice(),
            _ => &[],
        };
        let found: Vec<_> = found
            .iter()
            .filter(|java| !java.managed)
            .enumerate()
            .map(|(place, java)| {
                let path = java.program.to_string_lossy().into_owned();
                let label = format!("{} · {path}", described(java));
                widgets::block_button(("found-java", place), Tone::Inset, label, None)
                    .debug_selector(move || format!("found-java-{place}"))
                    .text_sm()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        show(&this.java.path, &path, window, cx);
                        this.java_path_edited(cx);
                    }))
            })
            .collect();
        v_flex()
            .gap_4()
            .max_w(rems(40.))
            .child(ui::text_field("java-path", "javaPath", &self.java.path))
            .child(buttons)
            .children(checked.map(|checked| checked.debug_selector(|| "java-checked".into())))
            .when(!found.is_empty(), |this| {
                this.child(ui::field(t("javaFound"), v_flex().gap_2().children(found)))
            })
    }
}
