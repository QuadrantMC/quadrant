//! Reading about several things in one command. Each is answered or says why
//! it couldn't be, and any that couldn't fails the command.

use anyhow::{Result, anyhow};
use futures::{StreamExt as _, stream};
use serde::Serialize;

use crate::{i18n, output::Report};

/// How many are asked for at once, which the providers put up with.
const AT_ONCE: usize = 4;

#[derive(Serialize)]
struct Answer<K, T> {
    #[serde(flatten)]
    asked: K,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

/// What `get` says of each of `asked`, in their order. One alone is answered as
/// it is, without a list around it.
pub async fn each<K, T>(
    mut asked: Vec<K>,
    name: impl Fn(&K) -> String,
    get: impl AsyncFn(&K) -> Result<T>,
    show: impl Fn(&T) -> String,
) -> Result<Report>
where
    K: Serialize,
    T: Serialize,
{
    if asked.len() == 1 {
        let only = asked.remove(0);
        return Report::new(&get(&only).await?, |it| show(it));
    }
    let get = &get;
    let answers: Vec<_> = stream::iter(asked)
        .map(|asked| async move {
            let got = get(&asked).await;
            (asked, got)
        })
        .buffered(AT_ONCE)
        .collect()
        .await;
    let mut failed = Vec::new();
    let mut texts = Vec::new();
    let answers: Vec<_> = answers
        .into_iter()
        .map(|(asked, got)| {
            let name = name(&asked);
            let (result, error) = match got {
                Ok(result) => (Some(result), None),
                Err(error) => {
                    failed.push(name.clone());
                    (None, Some(i18n::describe(error)))
                }
            };
            let text = match &result {
                Some(result) => show(result),
                None => error.clone().unwrap_or_default(),
            };
            texts.push(format!("== {name} ==\n{text}"));
            Answer {
                asked,
                result,
                error,
            }
        })
        .collect();
    let failure =
        (!failed.is_empty()).then(|| anyhow!("nothing to show for {}", failed.join(", ")));
    Ok(Report::new(&answers, |_| texts.join("\n\n"))?.failing_with(failure))
}
