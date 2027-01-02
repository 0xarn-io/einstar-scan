//! Claude reached straight through Anthropic's API, with a key the person typed in themselves.
//! No other program runs, and there are no tools but ours.
//!
//! The conversation is only ever added to: Anthropic checks that what the model thought is
//! sent back with everything that was before it.

use std::sync::{Arc, Mutex, PoisonError};

use anthropic::types::messages::{
    CacheControl, ContentBlock, ContentBlockDelta, ContentBlockParam, EffortLevel, MessageCreateParams, MessageParam, MessageStreamEvent, OutputConfig, StopReason,
    ThinkingConfigAdaptive, ThinkingDisplayMode, Tool, ToolInputSchema, ToolResultBlockParamContent, ToolResultBlockParamContentItem, ToolUseBlock,
};
use anthropic::types::models::{ModelInfoLifecycle, ModelListParams};
use anthropic::{ApiErrorKind, Client, Error};
use serde_json::{json, Value};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

use super::process::Told;
use super::{Choice, Event, Part, Status, Way, LONGEST_TEXT, TOOLS};
use crate::client::Viewer;
use crate::mcp;

/// The one agent that is no program.
pub const ID: &str = "api";
const WHERE: &str = "https://api.anthropic.com";
/// Used unless another one is chosen.
pub const MODEL: &str = "claude-opus-5-6";
const LONGEST_ANSWER: i64 = 64_000;
/// More rounds of tools than any sensible message needs.
const ROUNDS: usize = 200;

/// Where the key is kept. Nothing else ever holds it for long.
pub trait Safe: Send + Sync {
    fn get(&self) -> Result<Option<String>, String>;
    /// None takes it out.
    fn set(&self, key: Option<&str>) -> Result<(), String>;
}

/// The Windows Credential Manager, under this name.
pub struct Windows(pub &'static str);

impl Safe for Windows {
    fn get(&self) -> Result<Option<String>, String> {
        let kept = keyring::Entry::new(self.0, "Anthropic API key").and_then(|e| e.get_password());
        match kept {
            Ok(key) => Ok(Some(key)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(format!("The Windows Credential Manager cannot be read: {e}")),
        }
    }

    fn set(&self, key: Option<&str>) -> Result<(), String> {
        // When several programs use it at once, Windows can lose what it said it had done.
        for _ in 0..5 {
            let done = keyring::Entry::new(self.0, "Anthropic API key").and_then(|e| match key {
                Some(key) => e.set_password(key),
                None => e.delete_credential(),
            });
            match done {
                Ok(()) | Err(keyring::Error::NoEntry) => {}
                Err(e) => return Err(format!("The Windows Credential Manager did not take it: {e}")),
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
            if self.get()?.as_deref() == key {
                return Ok(());
            }
        }
        Err(match key {
            Some(_) => "The Windows Credential Manager did not keep the key. Enter it once more",
            None => "The key is still in the Windows Credential Manager. Remove it once more",
        }.into())
    }
}

/// What can be a key at all; spaces and lines around it come from copying.
pub fn cleaned(text: &str) -> Result<&str, String> {
    let key = text.trim();
    if key.len() < 20 || key.len() > 400 || !key.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("This does not look like an API key. Copy it once more from the Claude Console".into());
    }
    Ok(key)
}

enum Do {
    Say(Vec<ContentBlockParam>),
    Stop,
    Model(String),
    End,
}

pub struct Api(UnboundedSender<Do>);

impl Api {
    /// `place` is another address than Anthropic's, for tests.
    pub fn start(key: String, place: Option<String>, note: String, viewer: Arc<dyn Viewer + Send>, told: impl Fn(Told) + Send + 'static) -> Result<Api, String> {
        // A test must not fail because this computer had no connection to spare for a second.
        let tries = if place.is_some() { 6 } else { Client::DEFAULT_MAX_RETRIES };
        let client = Client::builder().api_key(key).base_url(place.unwrap_or_else(|| WHERE.into())).max_redirects(0).max_retries(tries).build().map_err(|e| e.to_string())?;
        // Waiting for the net costs nothing: one thread is enough.
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
        let (to, tasks) = unbounded_channel();
        std::thread::spawn(move || {
            let told = Mutex::new(told);
            let tell = |e: Event| told.lock().unwrap_or_else(PoisonError::into_inner)(Told::Event(e));
            let talk = || runtime.block_on(Talk { client, viewer, tell: &tell, tasks, params: first(&note), later: None, window: Vec::new() }.run());
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(talk)).is_err() {
                tell(Event::Failed("The assistant had a fault and was ended. Start it again".into()));
            }
            // A command that still waits for something must not hold this up.
            runtime.shutdown_background();
        });
        Ok(Api(to))
    }

    fn send(&self, what: Do) {
        self.0.send(what).ok();
    }
}

impl Way for Api {
    fn say(&mut self, parts: &[Part]) {
        let block = |p: &Part| match p {
            Part::Text(t) => json!({ "type": "text", "text": t }),
            Part::Picture { mime, data } => picture(mime, data),
        };
        self.send(Do::Say(parts.iter().filter_map(|p| ContentBlockParam::try_from(block(p)).ok()).collect()));
    }

    fn stop(&mut self) {
        self.send(Do::Stop);
    }

    fn choose(&mut self, id: &str, value: &str) {
        if id == "model" {
            self.send(Do::Model(value.into()));
        }
    }

    fn end(&mut self) {
        self.send(Do::End);
    }
}

fn picture(mime: &str, data: &str) -> Value {
    json!({ "type": "image", "source": { "type": "base64", "media_type": mime, "data": data } })
}

/// A conversation without a word yet.
fn first(note: &str) -> MessageCreateParams {
    let tools = mcp::tools().into_iter().filter_map(|t| {
        let schema = ToolInputSchema::try_from(t["inputSchema"].clone()).ok()?;
        Some(Tool::new(t["name"].as_str()?, schema).description(t["description"].as_str()?))
    });
    let params = MessageCreateParams::new(MODEL, Vec::<MessageParam>::new(), LONGEST_ANSWER)
        .system(note)
        .thinking(ThinkingConfigAdaptive::new().display(ThinkingDisplayMode::Summarized))
        .output_config(OutputConfig::new().effort(EffortLevel::Medium))
        // What was said before is read again with every step, at a tenth of the price or less.
        .cache_control(CacheControl::ephemeral());
    tools.fold(params, MessageCreateParams::add_tool)
}

/// What went wrong, for a person; true when the key is the reason.
fn said(e: &Error) -> (String, bool) {
    let Error::Api(api) = e else {
        // Names the computer that was asked and what the system said, and nothing of the conversation or the key.
        if matches!(e, Error::Timeout(_) | Error::Connection(_)) {
            crate::log::note(&format!("the assistant has no connection: {e}"));
        }
        let net = match e {
            Error::Timeout(_) => "Anthropic did not answer in time. Try again",
            Error::Connection(_) => "Anthropic cannot be reached. Check the internet connection",
            _ => return (format!("This did not work: {e}"), false),
        };
        return (net.into(), false);
    };
    let why = api.message().unwrap_or("no reason given");
    match api.kind() {
        ApiErrorKind::Authentication => ("Anthropic did not accept the API key. Enter it again, or make a new one in the Claude Console".into(), true),
        ApiErrorKind::PermissionDenied => (format!("This API key may not do that: {why}"), true),
        ApiErrorKind::PaymentRequired => (format!("Anthropic reports a problem with payment: {why}"), false),
        ApiErrorKind::RateLimit => (format!("Too much was asked of Anthropic for now: {why}"), false),
        ApiErrorKind::ContentTooLarge => ("This conversation has become too long. Start a new one".into(), false),
        ApiErrorKind::Overloaded | ApiErrorKind::ServiceUnavailable | ApiErrorKind::InternalServerError => ("Anthropic has too much to do or a fault of its own. Try again in a while".into(), false),
        _ => (format!("Anthropic refused this: {why}"), false),
    }
}

/// Why it was not ended by an answer.
enum Ended {
    Stopped,
    Gone,
    Failed(Error),
}

struct Talk<'a> {
    client: Client,
    viewer: Arc<dyn Viewer + Send>,
    tell: &'a (dyn Fn(Event) + 'a),
    tasks: UnboundedReceiver<Do>,
    params: MessageCreateParams,
    /// Chosen while an answer came, for the next message.
    later: Option<String>,
    /// How much each model can keep in mind.
    window: Vec<(String, u64)>,
}

impl Talk<'_> {
    /// Waits until the person stops it.
    async fn stopped(tasks: &mut UnboundedReceiver<Do>, later: &mut Option<String>) -> Ended {
        loop {
            match tasks.recv().await {
                Some(Do::Stop) => return Ended::Stopped,
                None | Some(Do::End) => return Ended::Gone,
                Some(Do::Model(id)) => *later = Some(id),
                // Nothing is said meanwhile.
                Some(Do::Say(_)) => {}
            }
        }
    }

    /// Waits until this agent is not wanted any more.
    async fn gone(tasks: &mut UnboundedReceiver<Do>) {
        while !matches!(tasks.recv().await, None | Some(Do::End)) {}
    }

    async fn run(mut self) {
        // Costs nothing, and shows whether the key works.
        let asked = async {
            let mut pages = self.client.models().list(ModelListParams::new()).auto_pager();
            let mut all = Vec::new();
            while let Some(m) = pages.try_next().await? {
                all.push(m);
            }
            Ok::<_, Error>(all)
        };
        let asked = tokio::select! {
            biased;
            // The key may have been removed meanwhile.
            () = Self::gone(&mut self.tasks) => return,
            all = asked => all,
        };
        let models = match asked {
            Ok(all) => all,
            Err(e) => {
                let (why, key) = said(&e);
                return (self.tell)(if key { Event::NoKey(why) } else { Event::Failed(why) });
            }
        };
        let models: Vec<_> = models.into_iter().filter(|m| m.lifecycle == ModelInfoLifecycle::Active).collect();
        self.window = models.iter().filter_map(|m| Some((m.id.clone(), m.max_input_tokens?.try_into().ok()?))).collect();
        let Some(model) = models.iter().find(|m| m.id == MODEL).or(models.first()).map(|m| m.id.clone()) else {
            return (self.tell)(Event::Failed("This API key has no model to use".into()));
        };
        self.params.model = model.as_str().into();
        let options = models.iter().map(|m| (m.id.clone(), m.display_name.clone(), String::new())).collect();
        (self.tell)(Event::Choices(vec![Choice { id: "model".into(), name: "Model".into(), value: model, options }]));
        (self.tell)(Event::Ready { pictures: true });
        while let Some(task) = self.tasks.recv().await {
            match task {
                Do::Say(blocks) => {
                    if self.message(blocks).await {
                        return;
                    }
                    if let Some(id) = self.later.take() {
                        self.params.model = id.as_str().into();
                    }
                }
                Do::Model(id) => self.params.model = id.as_str().into(),
                Do::Stop => {}
                Do::End => return,
            }
        }
    }

    /// Answers a message. True when the conversation is over.
    async fn message(&mut self, blocks: Vec<ContentBlockParam>) -> bool {
        let before = self.params.messages.len();
        self.params.messages.push(MessageParam::user(blocks));
        let mut why = None;
        for round in 0.. {
            if round == ROUNDS {
                why = Some("It did as much as it may in one go. Write again to let it go on".into());
                break;
            }
            let reply = match self.reply().await {
                Ok(r) => r,
                Err(Ended::Stopped) => break,
                Err(Ended::Gone) => return true,
                Err(Ended::Failed(e)) => {
                    // What Anthropic does not take now it will not take later either.
                    if matches!(&e, Error::Api(a) if matches!(a.kind(), ApiErrorKind::BadRequest | ApiErrorKind::ContentTooLarge)) {
                        self.params.messages.truncate(before);
                    }
                    let (text, key) = said(&e);
                    if key {
                        (self.tell)(Event::NoKey(text));
                        return true;
                    }
                    why = Some(text);
                    break;
                }
            };
            let (stop, calls) = reply;
            match stop {
                Some(StopReason::ToolUse) => match self.tools(calls).await {
                    Ok(()) => {}
                    Err(Ended::Gone) => return true,
                    Err(_) => break,
                },
                Some(StopReason::PauseTurn) => {}
                Some(StopReason::EndTurn | StopReason::StopSequence) => break,
                Some(StopReason::MaxTokens) => why = Some("The answer got too long and was cut off".into()),
                Some(StopReason::Refusal) => why = Some("Claude declined to go on with this. Say it in another way, or start a new conversation".into()),
                Some(StopReason::ModelContextWindowExceeded) => why = Some("This conversation has become too long. Start a new one".into()),
                _ => why = Some("The answer ended in a way this program does not know".into()),
            }
            if why.is_some() {
                break;
            }
        }
        (self.tell)(Event::Done { why });
        false
    }

    /// One answer of the model, shown while it comes. It is kept if it is whole.
    async fn reply(&mut self) -> Result<(Option<StopReason>, Vec<ToolUseBlock>), Ended> {
        let asked = async {
            let mut stream = self.client.messages().create_stream(&self.params).accumulate().await?;
            while let Some(event) = stream.try_next().await? {
                let MessageStreamEvent::ContentBlockDelta(d) = &event else { continue };
                match &d.delta {
                    ContentBlockDelta::Text(t) => (self.tell)(Event::Text { thought: false, text: t.text.clone() }),
                    ContentBlockDelta::Thinking(t) => (self.tell)(Event::Text { thought: true, text: t.thinking.clone() }),
                    _ => {}
                }
            }
            Ok::<_, Error>(stream.final_message().await?)
        };
        let mut message = tokio::select! {
            biased;
            ended = Self::stopped(&mut self.tasks, &mut self.later) => return Err(ended),
            m = asked => m.map_err(Ended::Failed)?,
        };
        let u = &message.usage;
        let used = u.input_tokens + u.cache_read_input_tokens.unwrap_or(0) + u.cache_creation_input_tokens.unwrap_or(0) + u.output_tokens;
        if let Some((_, of)) = self.window.iter().find(|w| w.0 == self.params.model.as_str()) {
            (self.tell)(Event::Used(used.try_into().unwrap_or(0), *of));
        }
        // Empty text is given but not taken.
        message.content.retain(|b| !matches!(b, ContentBlock::Text(t) if t.text.is_empty()));
        let stop = message.stop_reason.clone();
        let calls: Vec<_> = message.tool_uses().cloned().collect();
        // What was cut off or refused is not said again, as a tool may have been half asked for.
        if !message.content.is_empty() && matches!(stop, Some(StopReason::ToolUse | StopReason::EndTurn | StopReason::PauseTurn | StopReason::StopSequence)) {
            self.params.messages.push(message.into());
        }
        Ok((stop, calls))
    }

    /// Runs what it asked for, one after the other. Each gets an answer, also when it is stopped.
    async fn tools(&mut self, calls: Vec<ToolUseBlock>) -> Result<(), Ended> {
        let mut answers = Vec::new();
        let mut ended = None;
        for call in &calls {
            if ended.is_some() {
                answers.push(call.error_result("The person stopped this"));
                continue;
            }
            let tool = |status, input, output| Event::Tool { id: call.id.clone(), title: Some(format!("mcp__{TOOLS}__{}", call.name)), status: Some(status), input, output };
            (self.tell)(tool(Status::Running, serde_json::to_value(&call.input).ok(), None));
            let (viewer, asked) = (self.viewer.clone(), json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": call.name, "arguments": call.input } }));
            let work = tokio::task::spawn_blocking(move || mcp::handle(viewer.as_ref(), &asked));
            let answer = tokio::select! {
                biased;
                e = Self::stopped(&mut self.tasks, &mut self.later) => {
                    ended = Some(e);
                    answers.push(call.error_result("The person stopped this"));
                    continue;
                }
                a = work => a.ok().flatten().unwrap_or_default(),
            };
            let (result, failed) = (&answer["result"], !answer["result"].is_object() || answer["result"]["isError"] == true);
            let blocks: Vec<_> = result["content"].as_array().into_iter().flatten().filter_map(|c| ToolResultBlockParamContentItem::try_from(match c["type"].as_str() {
                Some("image") => picture(c["mimeType"].as_str().unwrap_or_default(), c["data"].as_str().unwrap_or_default()),
                _ => json!({ "type": "text", "text": c["text"] }),
            }).ok()).collect();
            let text = result["content"][0]["text"].as_str().or(answer["error"]["message"].as_str()).unwrap_or("It failed").to_string();
            (self.tell)(tool(if failed { Status::Failed } else { Status::Done }, None, Some(super::acp::cut(&text, LONGEST_TEXT))));
            let content: ToolResultBlockParamContent = if blocks.is_empty() { text.into() } else { blocks.into() };
            answers.push(if failed { call.error_result(content) } else { call.result(content) });
        }
        self.params.messages.push(MessageParam::user(answers));
        ended.map_or(Ok(()), Err)
    }
}
