//! The button over the list that says what it is ordered by, and its menu.

use gpui::{
    Anchor, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _,
    div, rems,
};
use gpui_component::{
    Icon, h_flex,
    menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
};
use quadrant_core::entries::order::Order;

use super::{groups, list::ModpackList, menu};
use crate::{
    arrangement::Arrangement,
    assets::MdIcon,
    i18n::{t, t_with},
    launcher,
    pages::{pack_ui::muted, recently_deleted},
    theme::Tone,
    widgets,
};

/// An order by the name the tests call it, its name in the locales and its icon.
fn look(order: Order, is_shown: bool) -> (&'static str, &'static str, MdIcon) {
    match order {
        // Without the launcher nothing is played here.
        Order::LastPlayed if !is_shown => ("order-last", "orderLastSynced", MdIcon::History),
        Order::LastPlayed => ("order-last", "orderLastPlayed", MdIcon::History),
        Order::Name => ("order-name", "name", MdIcon::ViewList),
        Order::TimePlayed => ("order-time", "orderTimePlayed", MdIcon::Update),
        Order::Minecraft => ("order-minecraft", "minecraftVersion", MdIcon::SportsEsports),
    }
}

/// The order that the list has.
pub fn current(cx: &mut Context<ModpackList>) -> Order {
    match Arrangement::global(cx).read(cx).order() {
        Order::TimePlayed if !launcher::is_shown(cx) => Order::default(),
        order => order,
    }
}

pub fn button(cx: &mut Context<ModpackList>) -> impl IntoElement + use<> {
    let is_shown = launcher::is_shown(cx);
    let order = current(cx);
    let (_, label, _) = look(order, is_shown);
    let list = cx.entity();
    widgets::pill_button(
        "order",
        Tone::Control,
        t(label),
        Some(MdIcon::ExpandMore),
        cx,
    )
    .debug_selector(|| "order".into())
    .icon(Icon::new(MdIcon::ViewList).size_5())
    .accessibility_label(t_with("orderedBy", &[("order", &t(label))]))
    .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
        let all = Order::ALL.into_iter();
        let offered = all.filter(|order| is_shown || *order != Order::TimePlayed);
        let menu = offered.fold(menu, |menu, each| {
            let (name, label, icon) = look(each, is_shown);
            let choose = move |_: &mut _, cx: &mut _| Arrangement::set_order(each, cx);
            menu.item(ticked(
                menu::entry(name, label, icon, choose),
                each == order,
            ))
        });
        let shows_groups = Arrangement::global(cx).read(cx).groups().shown;
        let menu = menu.separator();
        let menu = match groups::in_use(cx).is_empty() {
            true => menu,
            false => {
                let toggle = menu::described(
                    "show-groups",
                    "showGroups",
                    "showGroupsHint",
                    MdIcon::Folder,
                    |_, cx| Arrangement::change_groups(cx, |groups| groups.shown = !groups.shown),
                );
                menu.item(ticked(toggle, shows_groups))
            }
        };
        menu.item(deleted_entry(&list, cx))
    })
}

/// `item` with a tick in place of its icon if it is what the list has.
fn ticked(item: PopupMenuItem, is_on: bool) -> PopupMenuItem {
    if is_on {
        item.checked(true).icon(Icon::new(MdIcon::Check))
    } else {
        item
    }
}

/// Opens what was recently deleted, and says how much that is. It is counted
/// anew whenever the menu opens, since much can delete something.
fn deleted_entry(list: &Entity<ModpackList>, cx: &mut Context<PopupMenu>) -> PopupMenuItem {
    cx.observe(list, |_, _, cx| cx.notify()).detach();
    list.update(cx, |list, cx| list.count_deleted(cx));
    let list = list.clone();
    PopupMenuItem::element(move |_, cx| {
        let count = list.read(cx).deleted().filter(|count| *count > 0);
        h_flex()
            .debug_selector(|| "recently-deleted".into())
            .flex_1()
            .gap_4()
            .child(div().flex_1().child(t("recentlyDeleted")))
            .children(count.map(|count| {
                muted(count.to_string())
                    .debug_selector(|| "deleted-count".into())
                    .min_w(rems(0.75))
            }))
    })
    .accessibility_label(t("recentlyDeleted"))
    .icon(Icon::new(MdIcon::Delete))
    .on_click(|_, window, cx| recently_deleted::open(window, cx))
}
