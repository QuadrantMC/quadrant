//! The Java the game runs with: Quadrant's own, or one that is there already.

use std::path::PathBuf;

use gpui::{
    Context, Div, Entity, InteractiveElement as _, IntoElement as _, ParentElement as _,
    PathPromptOptions, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    Window, div, prelude::FluentBuilder as _,
};
use gpui_component::{h_flex, input::InputState, v_flex};
use quadrant_core::{
    launcher::{
        java::{self, Java},
        platform::Platform,
    },
    models::{JavaChoice, JavaVendor},
};

use super::{OptionsForm, input, on_pick, show};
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

mod folders;
mod release;

use folders::Folders;
use release::Releases;

/// The Javas there are to choose from.
#[derive(Default)]
struct Javas {
    /// The major versions that Quadrant can install, by who builds them.
    available: Vec<(JavaVendor, Vec<u32>)>,
    installed: Vec<Java>,
}

pub struct JavaFields {
    javas: Loadable<Javas>,
    version: Picker<Version>,
    vendor: Picker<Option<JavaVendor>>,
    releases: Releases,
    folders: Folders,
    path: Entity<InputState>,
    /// The vendor that was picked. Another stands in for a version it doesn't
    /// build, and a path has none.
    preferred: Option<JavaVendor>,
    /// What was chosen here last, which `preferred` is about.
    chosen: Option<JavaChoice>,
    /// A path of one's own is wanted, though none may be typed yet.
    by_path: bool,
    /// That was picked, so the path shows though it may lead into one of the
    /// user's folders.
    wants_path: bool,
    /// What came of trying the Java at the path.
    checked: Loadable<Java>,
    _events: Subscription,
}

/// What is picked first. Who builds it is a choice of its own.
#[derive(Clone, PartialEq)]
enum Version {
    Automatic,
    Major(u32),
    /// The program of a Java in one of the user's folders.
    Added(PathBuf),
    /// A path, which has a field of its own.
    Own,
}

impl Javas {
    /// Every major version there is, the newest first.
    fn majors(&self) -> Vec<u32> {
        let majors = self.available.iter().flat_map(|(_, majors)| majors);
        let mut majors: Vec<_> = majors.copied().collect();
        majors.sort_unstable_by(|a, b| b.cmp(a));
        majors.dedup();
        majors
    }

    /// Who builds this one.
    fn vendors_of(&self, major: u32) -> Vec<JavaVendor> {
        let builds = self.available.iter();
        builds
            .filter(|(_, majors)| majors.contains(&major))
            .map(|(vendor, _)| *vendor)
            .collect()
    }
}

impl JavaFields {
    pub fn new(window: &mut Window, cx: &mut Context<OptionsForm>) -> Self {
        let form = cx.weak_entity();
        let version = Picker::new(
            Vec::new(),
            &Version::Automatic,
            move |version, cx| {
                let _ = form.update(cx, |form, cx| form.java_version_picked(version, cx));
            },
            window,
            cx,
        );
        let form = cx.weak_entity();
        let vendor = Picker::new(
            Vec::new(),
            &None,
            move |vendor, cx| {
                let _ = form.update(cx, |form, cx| form.java_vendor_picked(vendor, cx));
            },
            window,
            cx,
        );
        let (path, _events) = input(OptionsForm::java_path_edited, window, cx);
        Self {
            javas: Loadable::Idle,
            version,
            vendor,
            releases: Releases::new(window, cx),
            folders: Folders::new(),
            path,
            preferred: None,
            chosen: None,
            by_path: false,
            wants_path: false,
            checked: Loadable::Idle,
            _events,
        }
    }
}

/// "Automatic, Azul Zulu"
pub(super) fn automatic(vendor: Option<JavaVendor>) -> SharedString {
    let automatic = t("javaAutomatic");
    match vendor {
        Some(vendor) => format!("{automatic}, {}", vendor.name()).into(),
        None => automatic,
    }
}

/// Temurin's project is the better known of the two names.
fn provider(vendor: JavaVendor) -> &'static str {
    match vendor {
        JavaVendor::Temurin => "Eclipse Adoptium (Temurin)",
        _ => vendor.name(),
    }
}

/// "Java 21, Azul Zulu", or "Java 21.0.5, Azul Zulu" for that release alone.
pub(super) fn managed(vendor: JavaVendor, major: u32, version: Option<&str>) -> SharedString {
    let name = vendor.name();
    match version {
        Some(version) => format!("Java {version}, {name}").into(),
        None => format!("Java {major}, {name}").into(),
    }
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
        if self.own.java != self.java.chosen {
            self.java.preferred = self.own.java.as_ref().and_then(JavaChoice::vendor);
            self.java.chosen.clone_from(&self.own.java);
            self.java.wants_path = false;
        }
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

    fn java_version_picked(&mut self, version: Version, cx: &mut Context<Self>) {
        self.java.checked = Loadable::Idle;
        self.java.by_path = matches!(version, Version::Own | Version::Added(_));
        self.java.wants_path = version == Version::Own;
        let java = match version {
            Version::Automatic => JavaChoice::Automatic {
                vendor: self.java.preferred,
            },
            Version::Major(major) => match &self.own.java {
                // It may be from a vendor that isn't listed for it.
                Some(java @ JavaChoice::Managed { major: same, .. }) if *same == major => {
                    java.clone()
                }
                _ => {
                    let vendor = self.vendor_for(major);
                    JavaChoice::Managed {
                        vendor,
                        major,
                        version: None,
                    }
                }
            },
            Version::Added(program) => JavaChoice::Path {
                path: program.to_string_lossy().into_owned(),
            },
            // What was typed before is chosen again.
            Version::Own => return self.java_path_edited(cx),
        };
        self.choose_java(java, cx);
    }

    /// The preferred vendor if it builds this version, or else one that does.
    fn vendor_for(&self, major: u32) -> JavaVendor {
        let vendors = match &self.java.javas {
            Loadable::Ready(javas) => javas.vendors_of(major),
            _ => Vec::new(),
        };
        let preferred = self.java.preferred;
        let preferred = preferred.filter(|vendor| vendors.contains(vendor));
        preferred.or(vendors.first().copied()).unwrap_or_default()
    }

    fn java_vendor_picked(&mut self, picked: Option<JavaVendor>, cx: &mut Context<Self>) {
        self.java.preferred = picked;
        let java = match (&self.own.java, picked) {
            (Some(JavaChoice::Managed { major, .. }), Some(vendor)) => {
                let major = *major;
                JavaChoice::Managed {
                    vendor,
                    major,
                    version: None,
                }
            }
            _ => JavaChoice::Automatic { vendor: picked },
        };
        self.choose_java(java, cx);
    }

    fn choose_java(&mut self, java: JavaChoice, cx: &mut Context<Self>) {
        self.java.chosen = Some(java.clone());
        self.change(Group::Java, |options| options.java = Some(java), cx);
    }

    fn java_path_edited(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        self.java.checked = Loadable::Idle;
        let path = self.java.path.read(cx).value().trim().to_string();
        if self.java.by_path && self.has_own(Group::Java) && !path.is_empty() {
            self.choose_java(JavaChoice::Path { path }, cx);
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
        let style = self.style();
        // No heading says there what these are of.
        let (version_label, vendor_label, release_label) = match style {
            ui::Style::Cards => ("javaVersion", "javaProvider", "javaRelease"),
            ui::Style::Settings => (
                "settingsJavaVersion",
                "settingsJavaProvider",
                "settingsJavaRelease",
            ),
        };
        let own = self.own.java.clone().unwrap_or_default();
        let shown = match &own {
            JavaChoice::Path { path }
                if !self.java.wants_path && self.java.folders.has(path.as_ref()) =>
            {
                Version::Added(path.into())
            }
            _ if self.java.by_path => Version::Own,
            JavaChoice::Managed { major, .. } => Version::Major(*major),
            _ => Version::Automatic,
        };
        // Its path is what one of the user's own begins with.
        if let Version::Added(program) = &shown {
            show(&self.java.path, &program.to_string_lossy(), window, cx);
        }
        let release = match &own {
            JavaChoice::Managed {
                vendor,
                major,
                version,
            } if shown == Version::Major(*major) => {
                self.find_releases(*vendor, *major, cx);
                self.java.releases.offer(version, window, cx);
                Some(version.is_some())
            }
            _ => None,
        };
        let vendor = own.vendor();
        let javas = match &self.java.javas {
            Loadable::Ready(javas) => Some(javas),
            _ => None,
        };
        let mut majors = javas.map(Javas::majors).unwrap_or_default();
        let mut vendors: Vec<Option<JavaVendor>> = match shown {
            Version::Major(major) => {
                let vendors = javas.map(|javas| javas.vendors_of(major));
                vendors.into_iter().flatten().map(Some).collect()
            }
            _ => {
                let vendors = java::vendors(Platform::current());
                [None]
                    .into_iter()
                    .chain(vendors.into_iter().map(Some))
                    .collect()
            }
        };
        // What is chosen is always there to see, whatever could be listed.
        if let Version::Major(major) = shown
            && !majors.contains(&major)
        {
            majors.push(major);
        }
        let has_vendor = !matches!(shown, Version::Own | Version::Added(_));
        if has_vendor && !vendors.contains(&vendor) {
            vendors.push(vendor);
        }

        let mut versions = vec![Choice::translated("javaAutomatic", Version::Automatic)];
        let named = |major: u32| Choice::new(format!("Java {major}"), Version::Major(major));
        versions.extend(majors.into_iter().map(named));
        let added = self.java.folders.javas().into_iter().map(|java| {
            let added = Version::Added(java.program.clone());
            Choice::new(described(java), added)
        });
        versions.extend(added);
        versions.push(Choice::translated("javaOwnPath", Version::Own));
        self.java.version.offer(versions, &shown, window, cx);
        let vendors = vendors.into_iter().map(|vendor| match vendor {
            Some(it) => Choice::new(provider(it), vendor),
            None => Choice::translated("javaAnyProvider", vendor),
        });
        self.java
            .vendor
            .offer(vendors.collect(), &vendor, window, cx);

        let about = match shown {
            Version::Own | Version::Added(_) => Some("javaOwnPathHint"),
            // What there is to know of it is said of the release.
            Version::Major(_) if release == Some(true) => None,
            Version::Major(_) => Some("javaManagedHint"),
            Version::Automatic => Some("javaAutomaticHint"),
        };
        let mut about_vendor = Vec::new();
        if vendor.is_none() {
            about_vendor.push(t("javaAnyProviderHint"));
        }
        if vendor == Some(JavaVendor::Semeru) {
            about_vendor.push(t("javaSemeruHint"));
        }
        if shown == Version::Automatic && vendor.is_some_and(|it| it != JavaVendor::Mojang) {
            about_vendor.push(t("javaOldForgeHint"));
        }
        let about_vendor = about_vendor.join(" ");
        let about_vendor = (!about_vendor.is_empty()).then(|| style.hint(about_vendor));
        let is_listed = matches!(self.java.javas, Loadable::Ready(_));
        let version = style.picker("java-choice", &self.java.version);
        let provider = style.picker("java-provider", &self.java.vendor);
        let version = style.row(
            t(version_label),
            about.map(|about| style.hint(t(about))),
            version,
        );
        let provider = has_vendor.then(|| style.row(t(vendor_label), about_vendor, provider));
        let release = release.map(|is_pinned| {
            let picker = style.picker("java-release", &self.java.releases.picker);
            let is_listed = self.java.releases.are_listed();
            let picker = picker.when(is_listed, |this| {
                this.child(div().debug_selector(|| "releases-listed".into()))
            });
            let hint = is_pinned.then(|| style.hint(t("javaPinnedHint")));
            style.row(t(release_label), hint, picker)
        });
        let rows = [version].into_iter().chain(provider).chain(release);
        let rows = rows.map(Div::into_any_element);
        // An instance has them where its path is typed.
        let folders = match style {
            ui::Style::Cards if shown != Version::Own => Vec::new(),
            _ => self.render_java_folders(cx),
        };
        let shows_path = shown == Version::Own;
        v_flex()
            .when(is_listed, |this| {
                this.debug_selector(|| "java-listed".into())
            })
            .gap_3()
            .child(style.stack(rows.chain(folders)))
            .when(shows_path, |this| this.child(self.render_path(cx)))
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
                Some(widgets::hint(t_with("javaWorks", &[("java", &java)])))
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
            .child(ui::text_field("java-path", "javaPath", &self.java.path))
            .child(buttons)
            .children(checked.map(|checked| checked.debug_selector(|| "java-checked".into())))
            .when(!found.is_empty(), |this| {
                this.child(ui::field(t("javaFound"), v_flex().gap_2().children(found)))
            })
    }
}
