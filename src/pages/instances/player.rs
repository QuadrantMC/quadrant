//! Which Minecraft account plays an entry: the default one, or one of its own.
//! It is only a question for who has several.

use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, Window,
};
use quadrant_core::events::HostEvent;
use quadrant_host::{QuadrantHost, minecraft::ConnectedAccount};
use uuid::Uuid;

use super::ui;
use crate::{
    backend::Backend,
    events::HostEvents,
    i18n::{t, t_with},
    instances::{Change, Instances, Op},
    launcher,
    loadable::Reload,
    ops::{Ended, InFlight},
    prefs::Prefs,
    widgets::{self, Choice, Picker},
};

#[derive(Clone, PartialEq, Eq, Debug)]
struct Account {
    /// Unknown of one that was never used here nor checked. It can only play as
    /// the default one.
    uuid: Option<Uuid>,
    name: Option<String>,
}

pub struct PlayerChoice {
    id: String,
    /// The default one first.
    accounts: Vec<Account>,
    /// Whether these are all, as the server has them, and not only those that
    /// this computer knows.
    are_all: bool,
    chosen: Option<Uuid>,
    picker: Picker<Option<Uuid>>,
    reading: Reload,
}

/// Those who have played on this computer, whose names are here at once.
fn known(host: &QuadrantHost) -> Vec<Account> {
    let players = host.minecraft().offline_players().into_iter();
    let account = players.map(|player| Account {
        uuid: Some(player.uuid),
        name: Some(player.name),
    });
    account.collect()
}

impl From<ConnectedAccount> for Account {
    fn from(account: ConnectedAccount) -> Self {
        Self {
            uuid: account.connection.uuid,
            name: account.connection.name,
        }
    }
}

impl PlayerChoice {
    pub fn new(
        id: String,
        chosen: Option<Uuid>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let this = cx.weak_entity();
        let pick = move |account, cx: &mut gpui::App| {
            let _ = this.update(cx, |this, cx| this.pick(account, cx));
        };
        cx.subscribe(&HostEvents::global(cx), |this, _, event: &HostEvent, cx| {
            if matches!(event, HostEvent::AccountChanged) {
                this.accounts.clear();
                this.read(cx);
            }
        })
        .detach();
        cx.observe_global::<Prefs>(|_, cx| cx.notify()).detach();
        let ops = InFlight::<Op>::global(cx);
        cx.subscribe(&ops, |this, _, ended: &Ended<Op>, cx| {
            if let Op::Edit { id, change } = &ended.op
                && *id == this.id
                && matches!(change, Change::Account(_))
                && ended.result.is_err()
            {
                let instances = Instances::global(cx);
                let instance = instances.read(cx).get(id);
                this.chosen = instance.and_then(|info| info.instance.account);
                cx.notify();
            }
        })
        .detach();
        let mut this = Self {
            id,
            accounts: Vec::new(),
            are_all: false,
            chosen,
            picker: Picker::new(Vec::new(), &None, pick, window, cx),
            reading: Reload::default(),
        };
        this.read(cx);
        this
    }

    /// Shows `account`, which was chosen elsewhere.
    pub fn show(&mut self, account: Option<Uuid>, cx: &mut Context<Self>) {
        self.chosen = account;
        cx.notify();
    }

    pub fn read(&mut self, cx: &mut Context<Self>) {
        self.are_all = false;
        if !launcher::can_play(cx) {
            return;
        }
        let backend = Backend::global(cx);
        let here = backend.run(cx, |host| async move {
            Ok(tokio::task::spawn_blocking(move || known(&host)).await?)
        });
        let all = backend.run(
            cx,
            |host| async move { Ok(host.minecraft().status().await?) },
        );
        self.reading.start(cx.spawn(async move |this, cx| {
            if let Ok(here) = here.await {
                let _ = this.update(cx, |this, cx| {
                    // What the server said before is more.
                    if this.accounts.is_empty() {
                        this.accounts = here;
                        cx.notify();
                    }
                });
            }
            // Without a connection those from here have to do.
            let Ok(status) = all.await else { return };
            let _ = this.update(cx, |this, cx| {
                this.accounts = status.accounts.into_iter().map(Account::from).collect();
                this.are_all = true;
                cx.notify();
            });
        }));
    }

    #[cfg(feature = "screenshot")]
    pub fn preview(&mut self, names: &[&str], cx: &mut Context<Self>) {
        self.reading = Reload::default();
        let names = names.iter().enumerate();
        let account = names.map(|(place, name)| Account {
            uuid: Some(Uuid::from_u128(place as u128 + 1)),
            name: Some(name.to_string()),
        });
        self.accounts = account.collect();
        cx.notify();
    }

    fn pick(&mut self, account: Option<Uuid>, cx: &mut Context<Self>) {
        self.chosen = account;
        cx.notify();
        let op = Op::Edit {
            id: self.id.clone(),
            change: Change::Account(account),
        };
        // The op tells the stores, one of which may be what is drawn now.
        cx.defer(|cx| Instances::change(op, cx));
    }

    /// Whether there is something to choose, or was when it was.
    pub fn is_a_question(&self) -> bool {
        self.accounts.len() > 1 || self.chosen.is_some()
    }

    fn choices(&self, cx: &Context<Self>) -> Vec<Choice<Option<Uuid>>> {
        let hides = Prefs::global(cx).streamer_mode;
        // Hidden, only their places tell them apart.
        let name = |place: usize, name: &str| -> SharedString {
            match hides {
                true => format!("{} {}", t("minecraftAccount"), place + 1).into(),
                false => name.to_string().into(),
            }
        };
        let default = self.accounts.first().and_then(|it| it.name.as_deref());
        let default = match default {
            Some(default) => t_with("defaultAccount", &[("name", &name(0, default))]),
            None => t("minecraftDefault"),
        };
        let mut choices = vec![Choice::new(default, None)];
        let accounts = self.accounts.iter().enumerate();
        choices.extend(accounts.filter_map(|(place, account)| {
            let title = name(place, account.name.as_deref()?);
            Some(Choice::new(title, Some(account.uuid?)))
        }));
        if !choices.iter().any(|choice| choice.value == self.chosen) {
            choices.push(Choice::new(t("otherAccount"), self.chosen));
        }
        choices
    }
}

impl Render for PlayerChoice {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let choices = self.choices(cx);
        self.picker.offer(choices, &self.chosen, window, cx);
        let is_gone = self.are_all
            && self.chosen.is_some()
            && !self.accounts.iter().any(|it| it.uuid == self.chosen);
        let picker = self.picker.field();
        let picker = ui::wide(picker.debug_selector(|| "player".into()));
        ui::section_with(t("minecraftAccount"), picker).children(is_gone.then(|| {
            widgets::note(t("accountNotConnected")).debug_selector(|| "player-gone".into())
        }))
    }
}
