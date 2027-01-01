//! A search as it is played: what the last game left to be answered.

use serde::{Deserialize, Serialize};

use super::{Answer, Crash, Search, Suspects, Told};
use crate::{Result, error::ErrorCode};

/// What a round waits for.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum Waits {
    /// The game has to be played, or is right now.
    #[default]
    ForTheGame,
    /// The game is over, and the user says how it went.
    ForAnAnswer {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        crash: Option<Crash>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rounds {
    search: Search,
    #[serde(default)]
    waits: Waits,
}

impl Rounds {
    pub fn new(suspects: Suspects) -> Self {
        Self {
            search: Search::new(suspects),
            waits: Waits::ForTheGame,
        }
    }

    pub fn search(&self) -> &Search {
        &self.search
    }

    pub fn waits(&self) -> &Waits {
        &self.waits
    }

    /// The game of a round ended, with this crash if it was one. The crash that
    /// is looked for needs no answer of the user's.
    pub fn ended(&mut self, crash: Option<Crash>) {
        if self.search.verdict().is_some() {
            return;
        }
        let answer = crash.as_ref().and_then(|it| self.search.answer_of(it));
        match answer {
            Some(answer) => self.told(Told { answer, crash }),
            None => self.waits = Waits::ForAnAnswer { crash },
        }
    }

    /// Fails while there is nothing to answer.
    pub fn answer(&mut self, answer: Answer) -> Result<()> {
        let Waits::ForAnAnswer { crash } = std::mem::take(&mut self.waits) else {
            return Err(ErrorCode::InvalidRequest.into());
        };
        self.told(Told { answer, crash });
        Ok(())
    }

    fn told(&mut self, told: Told) {
        self.search.tell(told);
        self.waits = Waits::ForTheGame;
    }

    /// Takes the last answer back and asks for it again. Fails before the first.
    pub fn undo(&mut self) -> Result<()> {
        let told = self.search.undo().ok_or(ErrorCode::InvalidRequest)?;
        self.waits = Waits::ForAnAnswer { crash: told.crash };
        Ok(())
    }
}
