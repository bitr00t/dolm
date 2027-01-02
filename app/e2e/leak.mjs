// The leak suite for the app. Run it from app/ with `npm run leak`, after
// building the app (see e2e/README.md).
//
// 1. It makes a random marker and notes the time.
// 2. It starts the app on its own, without WebDriver, waits for the model
//    and lists the sockets of the app and its child processes. There must
//    be none.
// 3. It runs e2e/leak.e2e.ts through WebDriver. That spec translates a text
//    with the marker in it and samples the sockets during the job. Only
//    WebDriver's own loopback connection may show up.
// 4. Once the app has exited, it checks the output of the app and the test
//    run for the marker, and every file under the home and temp
//    directories that changed since step 1.
//
// `--expect <drill>` turns it around for the drill build: the app leaks on
// purpose (disk, log, socket or webview), and the run passes only if the
// matching check catches it and the others stay clean.
//
// Environment: DOLM_APP and DOLM_LEAKCHECK name the two binaries (both
// default to target/debug), DOLM_E2E_MODEL a real model, as for the
// latency spec. NATIVE_DRIVER as in wdio.conf.ts.

import { execFileSync, spawn } from 'node:child_process';
import { randomInt } from 'node:crypto';
import { mkdtempSync, rmSync, utimesSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const appDir = path.join(here, '..');
const exe = process.platform === 'win32' ? '.exe' : '';
const targetDir = process.env.CARGO_TARGET_DIR ?? path.join(appDir, '..', 'target');
const application = process.env.DOLM_APP ?? path.join(targetDir, 'debug', `dolm-app${exe}`);
const leakcheck = process.env.DOLM_LEAKCHECK ?? path.join(targetDir, 'debug', `dolm-leakcheck${exe}`);
const realModel = process.env.DOLM_E2E_MODEL && process.env.DOLM_E2E_MODEL !== 'mock';

const DRILLS = { disk: 'disk', webview: 'disk', log: 'log', socket: 'jobSockets' };
const expectArg = process.argv.indexOf('--expect');
const drill = expectArg > 0 ? process.argv[expectArg + 1] : undefined;
if (drill !== undefined && !(drill in DRILLS)) {
  console.error(`leak.mjs: unknown drill ${drill}; one of ${Object.keys(DRILLS).join(', ')}`);
  process.exit(2);
}

const marker = 'qz' + Array.from({ length: 14 }, () => String.fromCharCode(97 + randomInt(26))).join('');
const configDir = mkdtempSync(path.join(tmpdir(), 'dolm-leak-'));
// The glossary holds the marker too, so the terms take every path the text
// takes, pinned retries included. It's the user's own file and was there
// before the run, so it gets an older timestamp than the scan looks at.
const glossary = path.join(configDir, 'glossary.csv');
writeFileSync(glossary, `de,en\nMieter,tenant\nMietvertrag,lease\n${marker},${marker}\n`);
const before = new Date(Date.now() - 60_000);
utimesSync(glossary, before, before);
// Some file systems keep coarse timestamps; a little slack is cheap.
const since = Date.now() - 2000;
const env = {
  ...process.env,
  DOLM_APP: application,
  DOLM_LEAKCHECK: leakcheck,
  DOLM_E2E_CONFIG_DIR: configDir,
  DOLM_CONFIG_DIR: configDir,
  DOLM_E2E_SPEC: 'leak',
  DOLM_LEAK_MARKER: marker,
};
delete env.DOLM_LEAK_DRILL;
if (drill) env.DOLM_LEAK_DRILL = drill;
// A TOML literal string, so a Windows path needs no escapes.
let settings = `glossary = '${glossary}'\npin-missed-terms = true\n`;
if (realModel) {
  // So the app loads the model already for the check in step 2.
  settings = `model = "${process.env.DOLM_E2E_MODEL}"\n` + settings;
} else {
  env.DOLM_ENGINE = 'mock';
  env.DOLM_MODELS_DIR = path.join(configDir, 'models');
}
writeFileSync(path.join(configDir, 'settings.toml'), settings);

/// Run dolm-leakcheck; true when it found nothing.
function check(args) {
  try {
    execFileSync(leakcheck, args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'] });
    return { clean: true, report: null };
  } catch (e) {
    if (e.status === 1) return { clean: false, report: JSON.parse(e.stdout) };
    throw e;
  }
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// 2. The app on its own.
async function startupSockets() {
  const app = spawn(application, [], { env, stdio: 'ignore' });
  await sleep(realModel ? 20_000 : 8_000);
  const result = check(['sockets', '--pid', String(app.pid)]);
  app.kill();
  await new Promise((r) => (app.exitCode === null ? app.once('exit', r) : r()));
  await sleep(1000);
  return result;
}

// Passes a child's output through line by line, with the marker blanked
// out. Whatever shows the output may keep it: the CI runner writes the
// log of every step to files under home, and the scan would find the
// marker there.
function echo(stream, to) {
  const hide = new RegExp(marker, 'gi');
  let rest = '';
  stream.setEncoding('utf8');
  stream.on('data', (d) => {
    const lines = (rest + d).split('\n');
    rest = lines.pop();
    for (const l of lines) to.write(l.replace(hide, '<marker>') + '\n');
  });
  stream.on('end', () => rest && to.write(rest.replace(hide, '<marker>')));
}

// 3. The WebDriver run, with its output kept for step 4.
function webdriverRun() {
  return new Promise((resolve) => {
    const wdio = path.join(appDir, 'node_modules', '@wdio', 'cli', 'bin', 'wdio.js');
    const child = spawn(process.execPath, [wdio, 'run', './wdio.conf.ts'], {
      cwd: appDir,
      env,
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    let output = '';
    child.stdout.on('data', (d) => (output += d));
    child.stderr.on('data', (d) => (output += d));
    echo(child.stdout, process.stdout);
    echo(child.stderr, process.stderr);
    child.on('close', (code) => resolve({ code, output }));
  });
}

const startup = await startupSockets();
const run = await webdriverRun();
await sleep(1000);

const line = run.output.split('\n').find((l) => l.includes('leak-check {'));
const seen = line ? JSON.parse(line.slice(line.indexOf('{'))) : null;
const disk = check(['scan', '--since-ms', String(since), '--marker', marker, '--home-and-temp']);

const results = {
  startupSockets: startup.clean ? 'clean' : 'found',
  jobSockets: seen === null ? 'unknown' : seen.unexpected.length === 0 ? 'clean' : 'found',
  log: run.output.toLowerCase().includes(marker) ? 'found' : 'clean',
  disk: disk.clean ? 'clean' : 'found',
};

console.log('\nleak suite:');
console.log(`  translated:       ${seen?.translated ?? false} (socket samples: ${seen?.samples ?? 0})`);
console.log(`  glossary used:    ${seen?.glossary ?? false}`);
for (const [name, value] of Object.entries(results)) console.log(`  ${name.padEnd(16)}  ${value}`);
if (!startup.clean) console.log(JSON.stringify(startup.report.unexpected, null, 2));
if (seen?.unexpected.length) console.log(JSON.stringify(seen.unexpected, null, 2));
for (const hit of disk.report?.hits ?? []) console.log(`  on disk: ${hit.path} (${hit.encoding})`);

// The drill files are the drill's, not the machine's; don't leave them.
for (const hit of disk.report?.hits ?? []) {
  if (path.basename(hit.path).startsWith('dolm-drill-')) rmSync(hit.path, { force: true });
}
rmSync(configDir, { recursive: true, force: true });

const functional = run.code === 0 && seen?.translated === true && seen?.glossary === true;
let ok;
if (drill) {
  const want = DRILLS[drill];
  ok =
    functional &&
    results[want] === 'found' &&
    Object.entries(results).every(([k, v]) => k === want || v === 'clean');
  console.log(ok ? `\nthe ${drill} drill was caught` : `\nthe ${drill} drill was NOT caught as expected`);
} else {
  ok = functional && Object.values(results).every((v) => v === 'clean');
  console.log(ok ? '\nno leaks found' : '\nLEAK OR FAILURE, see above');
}
process.exit(ok ? 0 : 1);
