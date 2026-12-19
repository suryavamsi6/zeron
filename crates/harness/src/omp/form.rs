//! The narrow native projection of an OMP 19.8.3 form. This is deliberately not an HTML
//! renderer: consume our complete allowlisted grammar or refuse the whole form. Never send
//! the source HTML, defaults, hidden values, or arbitrary strings to the native input UI.
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use zeron_proto::{UserInputAnswer, UserInputQuestion};

const MAX_BYTES: usize = 8192;
const MAX_FIELDS: usize = 6;
const MAX_OPTIONS: usize = 8;

pub(crate) struct Form(Vec<Field>);

struct Field {
    id: String,
    name: String,
    title: String,
    multi: bool,
    choices: Vec<(String, String)>,
}

impl Form {
    pub(crate) fn from_frame(frame: &Value) -> Option<Self> {
        // OMP's own timer can submit defaults. Never present a deadline-bearing form as
        // requiring explicit consent; reply immediately with cancellation, not a timeout.
        if !frame["timeout"].is_null() {
            return None;
        }
        Self::parse(frame["html"].as_str()?)
    }

    fn parse(html: &str) -> Option<Self> {
        if html.len() > MAX_BYTES {
            return None;
        }
        let mut feed = Feed(html);
        feed.take("<form>")?;
        let mut fields = Vec::new();
        let mut names = BTreeSet::new();
        while !feed.at("</form>") {
            if fields.len() >= MAX_FIELDS {
                return None;
            }
            let field = Field::parse(&mut feed)?;
            if !names.insert(field.name.clone()) {
                return None;
            }
            fields.push(field);
        }
        feed.take("</form>")?;
        (!fields.is_empty() && feed.0.trim().is_empty()).then_some(Self(fields))
    }

    pub(crate) fn questions(&self) -> Vec<UserInputQuestion> {
        self.0
            .iter()
            .map(|field| UserInputQuestion {
                note: None,
                id: field.id.clone(),
                header: zeron_proto::OMP_NATIVE_FORM_HEADER.into(),
                question: field.title.clone(),
                options: field
                    .choices
                    .iter()
                    .map(|(label, _)| label.clone())
                    .collect(),
                multi_select: field.multi,
                prefill: None,
                multiline: false,
            })
            .collect()
    }

    pub(crate) fn encode(&self, answers: &[UserInputAnswer]) -> Option<Map<String, Value>> {
        if answers.len() != self.0.len() {
            return None;
        }
        let mut data = Map::new();
        for (field, answer) in self.0.iter().zip(answers) {
            if answer.question_id != field.id
                || answer.labels.is_empty()
                || answer.labels.len() > field.choices.len()
                || (!field.multi && answer.labels.len() != 1)
            {
                return None;
            }
            let mut unique = BTreeSet::new();
            let values: Vec<_> = answer
                .labels
                .iter()
                .map(|label| {
                    let (_, v) = field.choices.iter().find(|(known, _)| known == label)?;
                    unique.insert(v).then_some(v)
                })
                .collect::<Option<_>>()?;
            data.insert(
                field.name.clone(),
                if field.multi {
                    json!(values)
                } else {
                    json!(values[0])
                },
            );
        }
        Some(data)
    }
}

impl Field {
    fn parse(feed: &mut Feed<'_>) -> Option<Self> {
        feed.take("<fieldset>")?;
        feed.take("<legend>")?;
        let title = feed.text_to("</legend>", 256)?;
        let mut choices = Vec::new();
        let (name, multi) = if feed.at("<select") {
            let mut select = feed.tag("select")?;
            let name = name(select.remove("name")??)?;
            let multi = flag(&mut select, "multiple")?;
            flag(&mut select, "required")?;
            if !select.is_empty() {
                return None;
            }
            while !feed.at("</select>") {
                if choices.len() >= MAX_OPTIONS {
                    return None;
                }
                let mut option = feed.tag("option")?;
                let value = plain(option.remove("value")??, 96)?;
                flag(&mut option, "selected")?; // Never displayed or passed as a default.
                if !option.is_empty() {
                    return None;
                }
                choices.push((feed.text_to("</option>", 120)?, value));
            }
            feed.take("</select>")?;
            (name, multi)
        } else {
            let mut identity = None;
            while !feed.at("</fieldset>") {
                if choices.len() >= MAX_OPTIONS {
                    return None;
                }
                feed.take("<label>")?;
                let mut input = feed.tag("input")?;
                let multi = match input.remove("type")?? {
                    "radio" => false,
                    "checkbox" => true,
                    _ => return None,
                };
                let name = name(input.remove("name")??)?;
                let value = plain(input.remove("value")??, 96)?;
                flag(&mut input, "checked")?; // Never displayed or passed as a default.
                flag(&mut input, "required")?;
                if !input.is_empty() {
                    return None;
                }
                match &identity {
                    Some(current) if *current != (name.clone(), multi) => return None,
                    None => identity = Some((name, multi)),
                    _ => (),
                }
                choices.push((feed.text_to("</label>", 120)?, value));
            }
            identity?
        };
        feed.take("</fieldset>")?;
        // OMP treats a one-option multiple choice as a scalar. Require two options to
        // avoid presenting a one-way consent/acknowledgement cue instead of a real choice.
        let distinct = |part: fn(&(String, String)) -> &String| {
            choices.iter().map(part).collect::<BTreeSet<_>>().len() == choices.len()
        };
        if choices.len() < 2 || !distinct(|c| &c.0) || !distinct(|c| &c.1) {
            return None;
        }
        Some(Self {
            id: uuid::Uuid::new_v4().to_string(),
            name,
            title,
            multi,
            choices,
        })
    }
}

fn name(raw: &str) -> Option<String> {
    let text = plain(raw, 64)?;
    (!matches!(text.as_str(), "__proto__" | "prototype" | "constructor")
        && text
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c)))
    .then_some(text)
}

fn plain(raw: &str, limit: usize) -> Option<String> {
    let mut rest = raw;
    let mut decoded = String::new();
    while let Some((before, suffix)) = rest.split_once('&') {
        decoded.push_str(before);
        let (entity, after) = suffix.split_once(';')?;
        decoded.push(match entity {
            "amp" => '&',
            "quot" => '"',
            "apos" | "#39" | "#x27" => '\'',
            "lt" => '<',
            "gt" => '>',
            _ => return None,
        });
        rest = after;
    }
    decoded.push_str(rest);
    let display = decoded.trim();
    let lowered = display.to_ascii_lowercase();
    if display.is_empty() || display.len() > limit || display.chars().any(|c| {
        c.is_control() || matches!(c, '<' | '>' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}')
    }) || ["://", "www.", "javascript:", "data:", "mailto:", "password", "passphrase", "secret",
        "credential", "api key", "api_key", "token", "one-time code", "otp"].iter().any(|word| lowered.contains(word)) {
        return None;
    }
    // Never silently change the opaque form value; reject leading/trailing spaces there
    // via the attribute parser. Display labels may contain harmless indentation.
    Some(display.to_owned())
}

type Attrs<'a> = BTreeMap<&'a str, Option<&'a str>>;
fn flag(attrs: &mut Attrs<'_>, key: &str) -> Option<bool> {
    match attrs.remove(key) {
        None => Some(false),
        Some(None) => Some(true),
        Some(Some(_)) => None,
    }
}

struct Feed<'a>(&'a str);
impl<'a> Feed<'a> {
    fn at(&self, token: &str) -> bool {
        self.0.trim_start().starts_with(token)
    }
    fn take(&mut self, token: &str) -> Option<()> {
        self.0 = self.0.trim_start().strip_prefix(token)?;
        Some(())
    }
    fn text_to(&mut self, close: &str, limit: usize) -> Option<String> {
        let (text, rest) = self.0.split_once(close)?;
        self.0 = rest;
        plain(text, limit)
    }
    fn tag(&mut self, tag: &str) -> Option<Attrs<'a>> {
        self.take("<")?;
        self.0 = self.0.strip_prefix(tag)?;
        let mut attrs = BTreeMap::new();
        loop {
            let rest = self.0.trim_start();
            if let Some(rest) = rest.strip_prefix('>') {
                self.0 = rest;
                return Some(attrs);
            }
            if rest.len() == self.0.len() || attrs.len() >= 6 {
                return None;
            }
            let end = rest
                .bytes()
                .take_while(|b| b.is_ascii_lowercase() || *b == b'-')
                .count();
            if end == 0 {
                return None;
            }
            let (key, remain) = rest.split_at(end);
            self.0 = remain;
            let value = if let Some(remain) = remain.trim_start().strip_prefix('=') {
                let remain = remain.trim_start();
                let quote = remain
                    .chars()
                    .next()
                    .filter(|ch| matches!(ch, '\'' | '"'))?;
                let (value, rest) = remain[1..].split_once(quote)?;
                if value != value.trim() {
                    return None;
                }
                self.0 = rest;
                Some(value)
            } else {
                None
            };
            if attrs.insert(key, value).is_some() {
                return None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHOICES: &str = concat!(
        "<form><fieldset><legend>What &amp; when?</legend>",
        "<label><input type=\"radio\" name=\"slot\" value=\"am\" checked> Morning</label>",
        "<label><input type=\"radio\" name=\"slot\" value=\"pm\"> Evening</label></fieldset>",
        "<fieldset><legend>Extras?</legend><select name='extras' multiple required>",
        "<option value='mail' selected>Email</option><option value='print'>Paper</option></select></fieldset>",
        "</form>"
    );

    #[test]
    fn untimed_form_requires_explicit_selection_and_maps_opaque_values() {
        let form = Form::from_frame(&json!({"html":CHOICES})).unwrap();
        let questions = form.questions();
        assert_eq!(questions[0].question, "What & when?");
        assert_eq!(questions[0].options, ["Morning", "Evening"]);
        assert!(questions.iter().all(|q| q.prefill.is_none()));
        assert!(questions[1].multi_select);
        assert!(form.encode(&[]).is_none());
        let mut answers = [
            UserInputAnswer {
                question_id: questions[0].id.clone(),
                labels: vec!["Evening".into()],
            },
            UserInputAnswer {
                question_id: questions[1].id.clone(),
                labels: vec!["Paper".into()],
            },
        ];
        assert_eq!(
            form.encode(&answers).unwrap(),
            json!({"slot":"pm","extras":["print"]})
                .as_object()
                .unwrap()
                .clone()
        );
        answers[1].labels.push("Paper".into());
        assert!(form.encode(&answers).is_none());
        answers[1].labels = vec!["Other: free text".into()];
        assert!(form.encode(&answers).is_none());
        answers.swap(0, 1);
        assert!(form.encode(&answers).is_none());
    }

    #[test]
    fn rejects_complete_form_on_any_unsupported_or_unsafe_content() {
        for html in [
            CHOICES.replace("<form>", "<form action='https://example.org'>"),
            CHOICES.replace("Morning", "<a href='https://example.org'>Morning</a>"),
            CHOICES.replace("Morning", "&lt;img src=x&gt;"),
            CHOICES.replace("Evening", "Morning"),
            CHOICES.replace("value=\"pm\"", "value=\"am\""),
            CHOICES.replace("name='extras'", "name='slot'"),
            CHOICES.replace("checked>", "checked onclick='send()'>"),
            CHOICES.replace("checked>", "checked='checked'>"),
            CHOICES.replace("type=\"radio\"", "type=\"password\""),
            CHOICES.replace("<legend>Extras?</legend>", "<legend>API key</legend>"),
            CHOICES.replace("</form>", "<input type='hidden' value='x'></form>"),
            CHOICES.replace("<form>", "<form><script>test</script>"),
            CHOICES.replace("</fieldset>", "</fieldset>extra"),
            CHOICES.replace("<legend>", "<legend html='x'>"),
            CHOICES.replace("value='mail'", "value='mail' value='tamper'"),
            format!("{}{}", CHOICES, " ".repeat(MAX_BYTES)),
        ] {
            assert!(Form::parse(&html).is_none(), "accepted {html}");
        }
        for time in [json!(30000), json!(0), json!(-1), json!("invalid")] {
            assert!(Form::from_frame(&json!({"html":CHOICES,"timeout":time})).is_none());
        }
    }
}
