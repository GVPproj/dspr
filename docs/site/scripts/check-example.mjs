import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';

// Starlight validates the site, but not the links into it from the repository.
const readme = readFileSync('../../README.md', 'utf8');
for (const [, path] of readme.matchAll(/\]\(([^)#\s]+)/g)) {
  if (!URL.canParse(path)) assert(existsSync(`../../${path}`), `Broken README link: ${path}`);
}

const command = 'cargo run --example reference_tone';
const tolerance = 0.01;
function instructions(path) {
  const text = readFileSync(path, 'utf8');
  assert(text.split(/\r?\n/).includes(command), `Missing ${command} in ${path}`);
  return text;
}

instructions('src/content/docs/build.md');
const guide = instructions('src/content/docs/guides/peak-rms-gain.md');
assert(guide.includes(`±${tolerance} dB`), 'Missing or incorrect tolerance');

function readings(text) {
  const lines = text.trim().split(/\r?\n/);
  const cases = ['Input', 'Unity', 'Attenuated'];
  const levels = ['dBFS peak', 'dBFS RMS'];
  assert.equal(lines.length, cases.length, 'Expected one input and two outputs');

  const values = {};
  for (const [i, line] of lines.entries()) {
    assert.match(line, i === 0 ? /^Input:/ : /^Output:/);
    const fields = [...line.matchAll(/(\S+)\s+(dBFS peak|dBFS RMS|dB RMS gain)/g)];
    const labels = i === 0 ? levels : [...levels, 'dB RMS gain'];
    assert.deepEqual(fields.map(([, , label]) => label), labels, line);
    for (const [, value, label] of fields) {
      values[`${cases[i]} ${label}`] = Number(value);
    }
  }
  return values;
}

const block = guide.match(/```text\r?\n([\s\S]*?)```/);
assert(block, 'Missing reference tone readings');
const expected = readings(block[1]);
const [cargo, ...args] = command.split(' ');
const actual = readings(execFileSync(cargo, args, { cwd: '../..', encoding: 'utf8' }));
for (const [label, value] of Object.entries(expected)) {
  const measured = actual[label];
  assert(measured >= value - tolerance && measured <= value + tolerance,
    `${label}: guide says ${value} ±${tolerance} dB, measured ${measured}`);
}
console.log(`Reference tone readings match the guide within ±${tolerance} dB.`);
