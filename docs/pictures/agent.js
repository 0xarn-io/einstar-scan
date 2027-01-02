// A made-up agent for the picture of the Assistant panel (see README.md here). It is no AI and talks to nobody: whatever
// is written to it, it makes a watertight mesh through the program's own commands and tells what came out.
const { spawn } = require("child_process");
const send = m => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...m }) + "\n");
const news = update => send({ method: "session/update", params: { sessionId: "example", update } });
const say = text => news({ sessionUpdate: "agent_message_chunk", content: { type: "text", text } });
let door, number = 0;

// Lines of JSON, one message each.
function lines(stream, each) {
  let rest = "";
  stream.setEncoding("utf8");
  stream.on("data", d => {
    rest += d;
    for (let i; (i = rest.indexOf("\n")) >= 0; rest = rest.slice(i + 1)) if (rest.slice(0, i).trim()) each(JSON.parse(rest.slice(0, i)));
  });
}

// The program's commands, through the same door that a real agent uses.
async function connect() {
  const env = { ...process.env };
  for (const e of door.env || []) env[e.name] = e.value;
  const tools = spawn(door.command, door.args || [], { env, stdio: ["pipe", "pipe", "ignore"], windowsHide: true });
  const waiting = new Map();
  lines(tools.stdout, m => { if (waiting.has(m.id)) waiting.get(m.id)(m); });
  const write = m => tools.stdin.write(JSON.stringify({ jsonrpc: "2.0", ...m }) + "\n");
  const ask = (method, params) => new Promise(done => { waiting.set(++number, done); write({ id: number, method, params }); });
  await ask("initialize", { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "example", version: "0" } });
  write({ method: "notifications/initialized" });
  return async (id, params = {}) => {
    const input = { id, params }, toolCallId = "t" + ++number;
    news({ sessionUpdate: "tool_call", toolCallId, title: "mcp__einstar__call_command", status: "in_progress", rawInput: input });
    const { result, error } = await ask("tools/call", { name: "call_command", arguments: input });
    const text = error ? error.message : result.content.map(c => c.text || "").join("\n"), good = !error && !result.isError;
    news({ sessionUpdate: "tool_call_update", toolCallId, status: good ? "completed" : "failed", content: [{ type: "content", content: { type: "text", text } }] });
    if (!good) throw new Error(text);
    return JSON.parse(text);
  };
}

async function answer() {
  const run = await connect();
  say("I close every hole and then look at what came out.");
  await run("model.mesh", { type: "watertight" });
  await run("state.wait", { for: "ready", timeout_s: 100 });
  const model = await run("model.check");
  const size = model.size_mm.map(v => v.toFixed(1)).join(" x ");
  say(`\n\nThe mesh is ready:\n\n- **Size:** ${size} mm\n- **Triangles:** ${model.triangles.toLocaleString("en-US")}\n- **Open edges:** ${model.open_edges.count}`
    + (model.open_edges.count === 0 ? "\n\nNothing is open, so a slicer can take it. Shall I save it as 3MF?" : "\n\nIt is still open there."));
}

lines(process.stdin, async m => {
  const reply = result => send({ id: m.id, result });
  if (m.method === "initialize") return reply({ protocolVersion: 1, agentCapabilities: {}, authMethods: [] });
  if (m.method === "session/new") { door = m.params.mcpServers[0]; return reply({ sessionId: "example" }); }
  if (m.method === "session/prompt") { await answer().catch(e => say("That did not work: " + e.message)); return reply({ stopReason: "end_turn" }); }
  if (m.method && m.id !== undefined) send({ id: m.id, error: { code: -32601, message: "no " + m.method } });
});
process.stdin.on("end", () => process.exit(0));
