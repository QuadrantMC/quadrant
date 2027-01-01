//! Whether worlds are backed up before something else opens them.

use gpui::{Context, Div, StatefulInteractiveElement as _};

use quadrant_core::launcher::options::InstanceOptions;

use super::OptionsForm;
use crate::{i18n::t, instances::Group};

impl OptionsForm {
    pub(super) fn render_backups(&self, cx: &mut Context<Self>) -> Div {
        let on = self.own.back_up_worlds != Some(false);
        let (style, label) = (self.style(), t("backUpWorlds"));
        let switch = style
            .switch("back-up-worlds", label.clone(), on)
            .on_click(cx.listener(move |this, _, _, cx| {
                let set = |options: &mut InstanceOptions| options.back_up_worlds = Some(!on);
                this.change(Group::Backups, set, cx)
            }));
        style.row(label, Some(style.hint(t("backUpWorldsHint"))), switch)
    }
}
