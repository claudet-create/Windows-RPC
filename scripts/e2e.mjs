// Runs the app against a stand-in for Discord: node scripts/e2e.mjs <program> <exe> <name> <expected title or ->
import { spawn } from "node:child_process";
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { homedir } from "node:os";
import { join } from "node:path";

const [program, exe, name, title] = process.argv.slice(2);
const mac = process.platform === "darwin";
const config = join(mac ? join(homedir(), "Library/Application Support") : join(homedir(), ".config"), "com.realdawginc.windowsrpc");
const socket = join((mac ? process.env.TMPDIR : process.env.XDG_RUNTIME_DIR) ?? "/tmp", "discord-ipc-0");
mkdirSync(config, { recursive: true });
writeFileSync(join(config, "config.json"), JSON.stringify({ apps: [{ exe, name, kind: 2, media: true, on: true }] }));
rmSync(socket, { force: true });

const frame = (op, body) => {
  const text = Buffer.from(JSON.stringify(body));
  const head = Buffer.alloc(8);
  head.writeUInt32LE(op, 0);
  head.writeUInt32LE(text.length, 4);
  return Buffer.concat([head, text]);
};
const finish = (code, message) => {
  console.log(message);
  app.kill();
  process.exit(code);
};
createServer((pipe) => {
  let data = Buffer.alloc(0);
  pipe.on("error", () => {});
  pipe.on("data", (chunk) => {
    data = Buffer.concat([data, chunk]);
    while (data.length >= 8 && data.length >= 8 + data.readUInt32LE(4)) {
      const end = 8 + data.readUInt32LE(4);
      const [op, body] = [data.readUInt32LE(0), JSON.parse(data.subarray(8, end))];
      data = data.subarray(end);
      pipe.write(frame(1, op === 0 ? { cmd: "DISPATCH", evt: "READY" } : { cmd: body.cmd, evt: null, data: body.args?.activity }));
      const activity = body.args?.activity;
      if (activity) console.log(JSON.stringify(activity));
      if (activity?.name === name && (title === "-" || activity.details === title)) finish(0, "The app told Discord.");
    }
  });
}).listen(socket);
const app = spawn(program, { stdio: "inherit" });
app.on("exit", (code) => finish(1, `The app ended by itself: ${code}`));
setTimeout(() => finish(1, "Nothing reached Discord in 40 seconds."), 40_000);
