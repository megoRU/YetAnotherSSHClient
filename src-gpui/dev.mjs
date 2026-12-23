import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, linkSync, mkdtempSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { delimiter, isAbsolute, join } from "node:path";
import { fileURLToPath } from "node:url";

function findShaderCompiler() {
  const arch = process.arch === "ia32" ? "x86" : process.arch;
  const roots = [process.env.WindowsSdkDir, process.env["ProgramFiles(x86)"] && join(
    process.env["ProgramFiles(x86)"], "Windows Kits", "10",
  )];
  for (const root of roots.filter(Boolean)) {
    const bin = join(root, "bin");
    if (!existsSync(bin)) continue;
    const versions = readdirSync(bin);
    versions.sort((a, b) => b.localeCompare(a, "en", { numeric: true }));
    for (const version of versions) {
      const compiler = join(bin, version, arch, "fxc.exe");
      if (existsSync(compiler)) return compiler;
    }
  }
}

export async function gpui(command, args) {
  if (!["run", "build"].includes(command)) throw Error("Ожидалось run или build");
  const env = { ...process.env };
  if (process.platform === "win32" && !env.GPUI_FXC_PATH) {
    const compiler = findShaderCompiler();
    if (compiler) env.GPUI_FXC_PATH = compiler;
  }

  const cwd = fileURLToPath(new URL("./", import.meta.url));
  if (process.platform === "win32") env.AWS_LC_SYS_PREBUILT_NASM ??= "1";
  if (command === "run" && args[0] === "--hmr") {
    // dx invokes rustc from dependency directories as well as the project.
    // Ignore their rust-toolchain.toml files and never download a toolchain.
    env.RUSTUP_AUTO_INSTALL = "0";
    if (process.platform === "win32") env.RUSTUP_TOOLCHAIN = "stable";
    const hmrArgs = args.slice(1);
    const commandArgs = [
      "serve", "--desktop", "--bin", "yassh-client", "--hot-patch", "--features", "hot-reload",
      "--locked", "--addr", "127.0.0.1", "--open=false",
    ];
    if (process.platform === "win32") {
      // Local ThinLTO introduces anonymous LLVM symbols that dx's Windows fat link cannot resolve.
      const rustcArgs = hmrArgs.findIndex((arg) => arg === "--rustc-args" || arg.startsWith("--rustc-args="));
      if (rustcArgs === -1) {
        commandArgs.push("--rustc-args=-Clto=off");
      } else {
        const value = hmrArgs[rustcArgs] === "--rustc-args" ? rustcArgs + 1 : rustcArgs;
        if (value < hmrArgs.length) hmrArgs[value] += " -Clto=off";
      }
    }
    commandArgs.push(...hmrArgs);
    const { serve } = await import("./scripts/hmr.mjs");
    if (process.platform !== "win32") return serve(commandArgs, cwd, env);

    // dx 0.7 не перехватывает вызовы rustc в Cargo 1.100. Для GPUI нужен
    // rustc >= 1.100, причём dx вызывает его напрямую при сборке патча.
    // Подменяем только cargo в PATH дочернего процесса, оставляя единый rustc.
    const cargo = execFileSync("rustup", ["which", "--toolchain", "1.99.0", "cargo"],
      { cwd, env, encoding: "utf8" }).trim();
    // Windows сначала ищет cargo.exe рядом с dx.exe (обычно в .cargo/bin).
    const dx = process.env.PATH.split(delimiter)
      .filter(isAbsolute)
      .map(dir => join(dir, "dx.exe"))
      .find(existsSync);
    if (!dx) throw Error("Для HMR нужен Dioxus CLI 0.7.12 (dx.exe в PATH)");
    const bin = mkdtempSync(join(tmpdir(), "yassh-cargo-"));
    try {
      linkSync(cargo, join(bin, "cargo.exe"));
      const localDx = join(bin, "dx.exe");
      linkSync(dx, localDx);
      await serve(commandArgs, cwd, env, localDx);
    } finally {
      rmSync(bin, { recursive: true, force: true, maxRetries: 3 });
    }
  } else {
    // При очистке кэша могут оставаться распакованные исходники без .crate.
    // Используем только локальные версии из Cargo.lock, не меняя настройки Cargo.
    if (args.includes("--offline")) {
      const registry = join(env.CARGO_HOME || join(homedir(), ".cargo"), "registry");
      const index = "index.crates.io-1949cf8c6b5b557f";
      const lock = readFileSync(join(cwd, "Cargo.lock"), "utf8");
      const paths = [];
      for (const [, name, version] of lock.matchAll(/^name = "(gpui[\w-]*)"\r?\nversion = "([^"]+)"/gm)) {
        const dir = name + "-" + version;
        const src = join(registry, "src", index, dir);
        if (existsSync(join(registry, "cache", index, dir + ".crate"))) continue;
        if (existsSync(join(src, ".cargo-ok"))) paths.push(src.replaceAll("\\", "/"));
      }
      if (paths.length) args.unshift("--config", "paths=" + JSON.stringify(paths));
    }
    const commandArgs = [command, "--locked", ...args];
    const result = spawnSync("cargo", commandArgs, { cwd, env, stdio: "inherit" });
    if (result.error) console.error(result.error.message);
    process.exitCode = result.status ?? 1;
  }
}

await gpui("run", process.argv.slice(2));
