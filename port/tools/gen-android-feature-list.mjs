#!/usr/bin/env node
// Exports the RSCode feature ledger (port/ledger/units/*.md) into a JSON manifest
// bundled inside Android assets so the in-app feature tester can map on-device probe
// results across every VS Code 1.150.0 unit tracked by RSCode.

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const root = path.resolve(__dirname, '../..');
const unitsDir = path.join(root, 'port/ledger/units');
const outPath = process.argv[2] || path.join(root, 'android/app/src/main/assets/app/feature-ledger.json');

const units = [];
let verified = 0;
let removed = 0;
let na = 0;

for (const file of fs.readdirSync(unitsDir).filter((f) => f.endsWith('.md')).sort()) {
  const text = fs.readFileSync(path.join(unitsDir, file), 'utf8');
  for (const line of text.split(/\r?\n/)) {
    if (!line.startsWith('|')) continue;
    const cols = line.split('|').slice(1, -1).map((s) => s.trim());
    if (cols.length < 4 || cols[0] === 'id' || cols[0].startsWith('---')) continue;
    const [id, area, milestone, status] = cols;
    if (!id) continue;
    if (status === 'verified') verified++;
    else if (status === 'removed') removed++;
    else if (status === 'n/a') na++;
    units.push({ id, area, milestone, status });
  }
}

const payload = {
  generatedAt: new Date().toISOString(),
  total: units.length,
  verified,
  removed,
  na,
  units,
};

fs.mkdirSync(path.dirname(outPath), { recursive: true });
fs.writeFileSync(outPath, JSON.stringify(payload, null, 2) + '\n', 'utf8');
console.log(`Generated ${outPath}: ${units.length} total (${verified} verified, ${removed} removed, ${na} n/a)`);
