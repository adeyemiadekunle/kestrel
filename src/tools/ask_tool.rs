use crate::llm::types::ToolDefinition;
use crate::policy::{visible, Question};
use crate::tools::{Tool, ToolContext, ToolOutput};
use serde_json::{json, Value};

pub(crate) const ASK_USER: &str = "ask_user";

/// Lets the user decide something during a turn. The agent only offers it if somebody can answer.
pub struct AskUserTool;

struct ParsedQuestion {
    text: String,
    options: Vec<String>,
}

fn parse_one(obj: &Value) -> Result<ParsedQuestion, &'static str> {
    // What the user sees must not be able to change the terminal.
    let text = visible(obj["question"].as_str().unwrap_or_default().trim());
    let mut options: Vec<String> = Vec::new();
    for option in obj["options"].as_array().into_iter().flatten() {
        let words = option.as_str().unwrap_or_default().split_whitespace();
        let option = visible(&words.collect::<Vec<_>>().join(" "));
        if !option.is_empty() && !options.contains(&option) {
            options.push(option);
        }
    }
    if text.is_empty() || !(2..=6).contains(&options.len()) {
        return Err("ask_user needs a `question` and 2 to 6 different `options`");
    }
    let is_long = |text: &str, most| text.chars().count() > most;
    if is_long(&text, 1000) || options.iter().any(|option| is_long(option, 200)) {
        return Err("too long: the question may have 1000 characters, and each option 200");
    }
    Ok(ParsedQuestion { text, options })
}

fn parse_questions(args: &Value) -> Result<Vec<ParsedQuestion>, &'static str> {
    if let Some(arr) = args.get("questions").and_then(|v| v.as_array()) {
        if arr.is_empty() || arr.len() > 6 {
            return Err("ask_user `questions` must have 1 to 6 items");
        }
        let mut out = Vec::with_capacity(arr.len());
        for item in arr {
            out.push(parse_one(item)?);
        }
        return Ok(out);
    }
    Ok(vec![parse_one(args)?])
}

impl Tool for AskUserTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: ASK_USER.into(),
            description: "Ask the user to choose, and wait for the answer. Pass either a single `question` + `options` (and optionally follow up with another `ask_user` call once answered), or a `questions` array (1 to 6 items) to step through multiple clarifying questions one after another. Only for decisions that belong to the user and change what you do — not for what you can find out yourself or for permission to go on.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "question": { "type": "string", "description": "One question that makes sense on its own" },
                    "options": {
                        "type": "array",
                        "items": { "type": "string" },
                        "minItems": 2,
                        "maxItems": 6,
                        "description": "Short answers to choose from, the one you recommend first. The user may write another"
                    },
                    "questions": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 6,
                        "description": "Optional sequence of multiple questions asked one after another",
                        "items": {
                            "type": "object",
                            "properties": {
                                "question": { "type": "string" },
                                "options": {
                                    "type": "array",
                                    "items": { "type": "string" },
                                    "minItems": 2,
                                    "maxItems": 6
                                }
                            },
                            "required": ["question", "options"]
                        }
                    }
                }
            }),
        }
    }

    fn is_read_only(&self) -> bool {
        true
    }

    fn runs_alongside(&self, _args: &Value, _ctx: &ToolContext) -> bool {
        false
    }

    fn execute(&self, args: Value, ctx: &ToolContext) -> ToolOutput {
        let questions = match parse_questions(&args) {
            Ok(list) => list,
            Err(msg) => return ToolOutput::err(msg),
        };
        let approval = &ctx.policy.approval;
        if !approval.can_answer() {
            return ToolOutput::err("there is nobody to ask here, so decide yourself");
        }
        let total = questions.len();
        let mut results: Vec<String> = Vec::with_capacity(total);
        for (idx, item) in questions.into_iter().enumerate() {
            let prompt = if total > 1 {
                format!("[{}/{}] {}", idx + 1, total, item.text)
            } else {
                item.text.clone()
            };
            let reply = match approval.ask(&Question::new(prompt, item.options)) {
                Some(answer) => format!("The user answered: {answer}"),
                None => "The user gave no answer. Do what is safest and easiest to undo, and say in your report what you decided.".into(),
            };
            if total == 1 {
                results.push(format!("Question: {}\n{reply}", item.text));
            } else {
                results.push(format!("{}. Question: {}\n   {reply}", idx + 1, item.text));
            }
        }
        ToolOutput::ok(results.join("\n"))
    }
}
