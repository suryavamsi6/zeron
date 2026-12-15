//! Correlate the shim's per-request IDs, never the possibly repeated question
//! labels, question IDs or session IDs, with the engine's pending UI prompts.
use std::{
    collections::{BTreeMap, BTreeSet},
    future::poll_fn,
    task::Poll,
};

use futures::future::BoxFuture;
use serde_json::{Value, json};
use zeron_proto::{UserInputAnswer, UserInputQuestion};

use crate::{HarnessError, approval};

#[derive(Default)]
pub(super) struct Pending(BTreeMap<String, BoxFuture<'static, Value>>);

fn request_id(frame: &Value) -> Result<&str, HarnessError> {
    frame["id"]
        .as_str()
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(|| HarnessError::Protocol("Missing host request identity".into()))
}

impl Pending {
    pub(super) fn new_id(&self, frame: &Value) -> Result<String, HarnessError> {
        let id = request_id(frame)?;
        if self.0.contains_key(id) {
            return Err(HarnessError::Protocol(
                "Duplicate host request identity".into(),
            ));
        }
        Ok(id.to_owned())
    }

    pub(super) fn push(
        &mut self,
        id: String,
        answer: impl Future<Output = Value> + Send + 'static,
    ) {
        self.0.insert(id, Box::pin(answer));
    }

    pub(super) fn cancel(&mut self, frame: &Value) -> Result<(), HarnessError> {
        // Dropping *this* oneshot receiver triggers the engine's tx.closed()
        // branch and InputResolved for its own request. A late cancel is benign.
        self.0.remove(request_id(frame)?);
        Ok(())
    }

    pub(super) fn clear(&mut self) {
        self.0.clear();
    }

    pub(super) async fn next(&mut self) -> (String, Value) {
        // A handful of interactive prompts can overlap (e.g. descendants).
        // No detached task: the receiver is dropped immediately on cancellation.
        let answer = poll_fn(|cx| {
            for (id, future) in &mut self.0 {
                if let Poll::Ready(value) = future.as_mut().poll(cx) {
                    return Poll::Ready((id.clone(), value));
                }
            }
            Poll::Pending
        })
        .await;
        self.0.remove(&answer.0);
        answer
    }
}

pub(super) fn approval_result(id: &str, answers: Vec<UserInputAnswer>) -> Value {
    let allow = matches!(answers.as_slice(), [answer]
        if answer.question_id == id && answer.labels == [approval::ALLOW]);
    json!({"outcome": if allow { "allowed-once" } else { "rejected" }})
}

pub(super) struct Batch {
    pub(super) questions: Vec<UserInputQuestion>,
    fixed_actions: bool,
}

fn invalid() -> HarnessError {
    HarnessError::Protocol("Invalid SDK question or actions".into())
}

fn required(value: &Value) -> Result<&str, HarnessError> {
    value
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(invalid)
}

impl Batch {
    pub(super) fn parse(params: &Value) -> Result<Self, HarnessError> {
        let source = params["questions"]
            .as_array()
            .filter(|q| !q.is_empty())
            .ok_or_else(invalid)?;
        let mut ids = BTreeSet::new();
        let mut fixed_actions = false;
        let mut questions = Vec::new();
        for q in source {
            let id = required(&q["id"])?;
            if !ids.insert(id) {
                return Err(invalid());
            }
            let mut question = required(&q["question"])?.to_owned();
            if let Some(detail) = q["detail"].as_str() {
                question.push_str(&format!("\n\n{detail}"));
            }
            let mut options = Vec::new();
            for option in q["options"].as_array().into_iter().flatten() {
                let label = required(&option["label"])?.to_owned();
                if options.contains(&label) {
                    return Err(invalid());
                }
                if let Some(description) = option["description"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                {
                    question.push_str(&format!("\n{label}: {description}"));
                }
                options.push(label);
            }
            let multi_select = q["multiSelect"].as_bool().unwrap_or(false);
            let intent = &q["intent"];
            let kind = intent["kind"].as_str();
            let mut header = q["header"]
                .as_str()
                .unwrap_or("DeepSeek Harness")
                .to_owned();
            if matches!(kind, Some("approval" | "plan-review")) {
                required(&q["detail"])?;
                let approve = required(&intent["approve"])?;
                if !options.iter().any(|label| label == approve) {
                    return Err(invalid());
                }
                if kind == Some("approval") {
                    fixed_actions = true;
                    let reject = required(&intent["reject"])?;
                    let mut actions = BTreeSet::from([approve, reject]);
                    if let Some(always) = intent.get("always") {
                        let always = required(always)?;
                        if !actions.insert(always) {
                            return Err(invalid());
                        }
                        question.push_str(&format!("\nAlways allow: {always}"));
                    }
                    if multi_select
                        || source.len() != 1
                        || approve == reject
                        || actions.len() != options.len()
                        || !options.iter().all(|label| actions.contains(label.as_str()))
                    {
                        return Err(invalid());
                    }
                    question.push_str(&format!("\nAllow: {approve}\nDeny: {reject}"));
                    header = format!("Permission: {header}");
                } else {
                    question.push_str(&format!("\nApprove plan: {approve}"));
                    header = format!("Plan review: {header}");
                }
            }
            // Do not let a model-authored header turn a question into Zeron's
            // separate Yes/No tool-approval widget (which hides plan detail).
            if header.starts_with("Approve") {
                header = format!("DSH: {header}");
            }
            questions.push(UserInputQuestion {
                id: id.into(),
                header,
                question,
                options,
                multi_select,
                prefill: None,
                multiline: false,
                note: None,
            });
        }
        Ok(Self {
            questions,
            fixed_actions,
        })
    }

    pub(super) fn result(self, response: Vec<UserInputAnswer>) -> Value {
        if response.len() != self.questions.len() {
            return json!({"cancelled":true});
        }
        let mut encoded = Vec::new();
        for question in self.questions {
            let Some(answer) = response.iter().find(|a| a.question_id == question.id) else {
                return json!({"cancelled":true});
            };
            let mut seen = BTreeSet::new();
            if answer.labels.is_empty()
                || (!question.multi_select && answer.labels.len() != 1)
                || answer
                    .labels
                    .iter()
                    .any(|s| s.trim().is_empty() || !seen.insert(s))
            {
                return json!({"cancelled":true});
            }
            let (selected, custom): (Vec<_>, Vec<_>) = answer
                .labels
                .iter()
                .partition(|s| question.options.contains(s));
            let mut answer = json!({"id":question.id,"selected":selected});
            if !custom.is_empty() {
                if self.fixed_actions {
                    return json!({"cancelled":true});
                }
                answer["custom"] = custom
                    .into_iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join("\n")
                    .into();
            }
            encoded.push(answer);
        }
        json!({"answers":encoded})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::oneshot;

    fn answer(id: &str, labels: &[&str]) -> UserInputAnswer {
        UserInputAnswer {
            question_id: id.into(),
            labels: labels.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[tokio::test]
    async fn cancellation_drops_only_the_correlated_host_request() {
        let mut pending = Pending::default();
        // The engine watches tx.closed() and dispatches InputResolved for the
        // request. A different child can use exactly the same question id.
        let add = |pending: &mut Pending, id: &str| {
            let (tx, rx) = oneshot::channel();
            let id = pending.new_id(&json!({"id":id})).unwrap();
            pending.push(id, async move {
                approval_result("same", rx.await.unwrap_or_default())
            });
            tx
        };
        let root = add(&mut pending, "root");
        let child = add(&mut pending, "child");
        assert!(pending.new_id(&json!({"id":"child"})).is_err());
        assert!(pending.cancel(&json!({"id":""})).is_err());
        assert!(futures::poll!(Box::pin(pending.next())).is_pending());
        pending.cancel(&json!({"id":"child"})).unwrap();
        assert!(child.is_closed());
        assert!(!root.is_closed());
        assert!(child.send(vec![answer("same", &["Yes"])]).is_err());
        pending.cancel(&json!({"id":"child"})).unwrap();
        root.send(vec![answer("same", &["Yes"])]).unwrap();
        assert_eq!(
            pending.next().await,
            ("root".into(), json!({"outcome":"allowed-once"}))
        );
        assert!(pending.0.is_empty());
        let another = add(&mut pending, "another");
        pending.clear();
        assert!(another.is_closed());
    }

    #[test]
    fn tool_approval_requires_one_unambiguous_answer_to_this_challenge() {
        for answers in [
            vec![],
            vec![answer("other", &["Yes"])],
            vec![answer("q", &["No", "Yes"])],
            vec![answer("q", &["Yes"]), answer("q", &["Yes"])],
            vec![answer("q", &["No"])],
        ] {
            assert_eq!(approval_result("q", answers), json!({"outcome":"rejected"}));
        }
    }

    #[test]
    fn permissions_use_named_actions_not_positions_or_free_text() {
        let mut params = json!({"questions":[{"id":"q","question":"Permit access?",
            "detail":"One workspace", "intent":{"kind":"approval","approve":"Once","reject":"Deny","always":"Always"},
            "options":[{"label":"Deny"},{"label":"Always"},{"label":"Once"}]}]});
        let parsed = || Batch::parse(&params).unwrap();
        let q = &parsed().questions[0];
        assert!(q.question.contains("Always allow: Always"));
        assert!(q.question.contains("Allow: Once"));
        for labels in [&["custom"][..], &["Once", "Deny"], &[]] {
            assert_eq!(
                parsed().result(vec![answer("q", labels)]),
                json!({"cancelled":true})
            );
        }
        assert_eq!(
            parsed().result(vec![answer("q", &["Deny"])]),
            json!({"answers":[{"id":"q","selected":["Deny"]}]})
        );
        params["questions"][0]["intent"]["approve"] = json!("Deny");
        assert!(Batch::parse(&params).is_err());
    }

    #[test]
    fn plan_review_keeps_detail_and_descriptions_without_using_tool_approval_card() {
        let params = json!({"questions":[{"id":"p","header":"Approve changes","question":"Proceed?",
            "detail":"Plan with `code` and scope", "intent":{"kind":"plan-review","approve":"No"},
            "options":[{"label":"Yes"},{"label":"No","description":"Test option"}]}]});
        let batch = Batch::parse(&params).unwrap();
        assert!(!zeron_proto::is_approval(&batch.questions));
        let text = &batch.questions[0].question;
        assert!(text.contains("Plan with `code` and scope"));
        assert!(text.contains("No: Test option"));
        assert!(text.contains("Approve plan: No"));
        assert_eq!(
            batch.result(vec![answer("p", &["Yes"])]),
            json!({"answers":[{"id":"p","selected":["Yes"]}]})
        );
    }

    #[test]
    fn batches_restore_source_order_and_preserve_multi_select_with_custom_text() {
        let mut params = json!({"questions":[{"id":"one","question":"Choose","multiSelect":true,
            "options":[{"label":"A"},{"label":"B"}]}, {"id":"two","question":"Details?"}]});
        let parsed = || Batch::parse(&params).unwrap();
        let one = answer("one", &["A", "B", "other"]);
        assert_eq!(
            parsed().result(vec![answer("two", &["note"]), one.clone()]),
            json!({"answers":[
            {"id":"one","selected":["A","B"],"custom":"other"},{"id":"two","selected":[],"custom":"note"}]})
        );
        assert_eq!(
            parsed().result(vec![one.clone(), one]),
            json!({"cancelled":true})
        );
        params["questions"][1]["id"] = json!("one");
        assert!(Batch::parse(&params).is_err());
    }
}
