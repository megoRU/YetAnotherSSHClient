import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { createServer } from "node:net";
import { once } from "node:events";
import { createInterface } from "node:readline";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { open } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Readable } from "node:stream";
import { setTimeout as delay } from "node:timers/promises";

const windows = process.platform === "win32";

// Keep the terminal entirely owned by dx. Drain the log once more after exit.
async function* followLog(path, closed) {
  const file = await open(path, "r");
  let done = false;
  closed.then(() => { done = true; });
  try {
    while (true) {
      const last = done;
      const buffer = Buffer.allocUnsafe(65536);
      const { bytesRead } = await file.read(buffer);
      if (bytesRead) yield buffer.subarray(0, bytesRead);
      else if (last) return;
      else await delay(150);
    }
  } finally {
    await file.close();
  }
}

// dx 0.7.12 keeps serving after desktop exit. Use the CLI lifecycle events
// so a closed window ends the session and a failed patch gets a fresh base.
export async function serve(args, cwd, env, executable = "dx") {
  const guard = createServer(socket => socket.destroy());
  const key = createHash("sha256").update(cwd.toLowerCase()).digest("hex").slice(0, 16);
  try {
    guard.listen(windows ? `\\\\.\\pipe\\yassh-gpui-${key}` :
      { host: "127.0.0.1", port: 30000 + parseInt(key.slice(0, 4), 16) % 10000 });
    await once(guard, "listening");
  } catch (error) {
    if (error.code !== "EADDRINUSE") throw error;
    console.error("[hmr] GPUI HMR уже запущен для этого каталога");
    process.exitCode = 1;
    return;
  }

  let child;
  let stopping = false;
  function stop() {
    stopping = true;
    if (!child?.pid || child.exitCode !== null) return;
    if (windows) {
      spawnSync("taskkill", ["/PID", String(child.pid), "/T", "/F"], { windowsHide: true });
    } else {
      child.kill("SIGINT");
    }
  }
  process.on("SIGINT", stop);
  process.on("SIGTERM", stop);
  const interactive = process.stdin.isTTY && process.stdout.isTTY &&
    !args.some(arg => /^--(?:interactive|json-output|log-to-file)(=|$)/.test(arg));
  let directory;
  try {
    if (interactive) directory = mkdtempSync(join(tmpdir(), "yassh-hmr-"));
    let recovering = false;
    while (!stopping) {
      const log = interactive && join(directory, "events.log");
      if (log) writeFileSync(log, "");
      const flags = log ? ["--interactive=true", "--log-to-file", log] :
        ["--interactive=false", "--json-output"];
      child = spawn(executable, [...args, ...flags], {
        cwd, env, stdio: log ? "inherit" : ["ignore", "pipe", "inherit"],
      });
      child.once("error", error => console.error(`[hmr] dx: ${error.message}`));
      const closed = new Promise(resolve => child.once("close", resolve));
      let restart = false;
      const input = log ? Readable.from(followLog(log, closed), { objectMode: false }) : child.stdout;
      const lines = createInterface({ input });
      for await (const line of lines) {
        let message;
        if (log) {
          message = /^\[\w+\] dx(?:::\w+)*: (.*)/.exec(line)?.[1];
          if (!message) continue;
        } else {
          try { message = JSON.parse(line).message; } catch { /* plain cargo output */ }
        }
        if (typeof message !== "string") {
          console.log(line);
          continue;
        }
        // dx advertises interactive shortcuts even with --interactive=false.
        if (!log && message.includes("Serving your app:")) {
          console.log("[hmr] GPUI • Ctrl+C для выхода");
          continue;
        }
        const closedWindow = /^Application \[\w+\] exited gracefully/.test(message);
        if (!log && !closedWindow) console.log(message);
        if (stopping || child.killed) continue;
        if (message.startsWith("Hot-patching:")) recovering = false;
        if (closedWindow) {
          console.log("[hmr] Окно закрыто");
          stopping = true;
          child.kill();
        } else if (/^Application \[\w+\] exited with error:/.test(message) ||
                   message.startsWith("Failed to open app:") ||
                   message.startsWith("Ignoring patch rebuild for ")) {
          restart = !recovering || message.startsWith("Ignoring patch rebuild for ");
          child.kill();
        }
      }
      const code = await closed;
      // Forced shutdown bypasses dx's cursor and bracketed paste cleanup.
      if (log && child.killed) process.stdout.write("\x1b[?25h\x1b[?2004l");
      if (log && code === 0 && !restart) break;
      if (stopping) break;
      if (!restart) {
        process.exitCode = code || 1;
        break;
      }
      recovering = true;
      console.warn("[hmr] Запускаю полную сборку GPUI");
    }
  } finally {
    if (child?.pid && child.exitCode === null && !child.signalCode) stop();
    process.off("SIGINT", stop);
    process.off("SIGTERM", stop);
    guard.close();
    if (directory) rmSync(directory, { recursive: true, force: true });
  }
}
