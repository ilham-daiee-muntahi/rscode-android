import { expect, test } from 'bun:test';
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

function coverageBlock(units: string[], work: string[] = []) {
	const root = mkdtempSync(join(tmpdir(), 'readme-coverage-test-'));
	mkdirSync(join(root, 'port/tools'), { recursive: true });
	mkdirSync(join(root, 'upstream'));
	mkdirSync(join(root, 'port/ledger/units'), { recursive: true });
	for (const file of ['readme-coverage.ts', 'ledger.ts', 'vscode-src.ts']) {
		cpSync(join(import.meta.dir, file), join(root, 'port/tools', file));
	}
	writeFileSync(join(root, 'upstream/package.json'), '{"version": "1.148.0"}');
	writeFileSync(join(root, 'README.md'), '<!-- coverage:start -->\n<!-- coverage:end -->\n');
	const workHeader = ['| area | item | status | detail | check |', '|---|---|---|---|---|'];
	writeFileSync(join(root, 'port/ledger.md'), ['# Port ledger', '', ...workHeader, ...work.filter(row => !row.includes(' | done | '))].join('\n'));
	writeFileSync(join(root, 'port/ledger/done.md'), [...workHeader, ...work.filter(row => row.includes(' | done | '))].join('\n'));
	writeFileSync(join(root, 'port/ledger/units/a.md'), ['| unit | area | milestone | status | gaps | check |', '|---|---|---|---|---|---|', ...units].join('\n'));
	const run = Bun.spawnSync(['bun', join(root, 'port/tools/readme-coverage.ts')], { env: { ...process.env, VSCODE_SRC: 'upstream' } });
	expect(run.exitCode).toBe(0);
	const readme = readFileSync(join(root, 'README.md'), 'utf8');
	rmSync(root, { recursive: true });
	return readme;
}

test('with every covered part verified, the block names no open parts', () => {
	const readme = coverageBlock(['| a | port feature | M1 | verified |  | check |', '| b | port feature |  | removed |  | why |']);
	expect(readme).toContain('**1 of 1 items done (100%).** 1 of the 1 parts of VS Code 1.148.0 the port covers match upstream 1:1. 1 more parts are left out on purpose.');
	expect(readme).toContain('No part works with open gaps.');
	expect(readme).not.toContain('The other 0');
	expect(readme).not.toMatch(/\n\.\n/);
});

test('an open part is listed with its gap count', () => {
	const readme = coverageBlock(['| a | port feature | M1 | verified |  | check |', '| b | port feature | M1 | ported | [x S] | check |']);
	expect(readme).toContain('The other one works, with open gaps listed below.');
	expect(readme).toContain('`b` 1.');
});

test('the README coverage block matches the ledger (fix: bun port/tools/readme-coverage.ts)', () => {
	const repo = join(import.meta.dir, '../..');
	const readme = readFileSync(join(repo, 'README.md'), 'utf8');
	const root = mkdtempSync(join(tmpdir(), 'readme-coverage-test-'));
	mkdirSync(join(root, 'upstream'));
	// CI checks out no upstream/, so the version comes from the README itself.
	writeFileSync(join(root, 'upstream/package.json'), JSON.stringify({ version: readme.match(/parts of VS Code (\S+) the port/)![1] }));
	for (const path of ['README.md', 'port/ledger.md', 'port/ledger', 'port/tools/readme-coverage.ts', 'port/tools/ledger.ts', 'port/tools/vscode-src.ts']) {
		cpSync(join(repo, path), join(root, path), { recursive: true });
	}
	const run = Bun.spawnSync(['bun', join(root, 'port/tools/readme-coverage.ts')], { env: { ...process.env, VSCODE_SRC: 'upstream' } });
	expect(run.exitCode).toBe(0);
	const generated = readFileSync(join(root, 'README.md'), 'utf8');
	rmSync(root, { recursive: true });
	expect(generated).toBe(readme);
});

test('open milestone work rows keep the total below 100%', () => {
	const readme = coverageBlock(['| a | port feature | M1 | verified |  | check |'], ['| M23 Linux | a.rs:1 | done | [linux S] x |  |', '| M23 Linux | b.rs:1 | open | [linux S] y |  |', '| M24 Windows | c.rs:1 | in progress | [windows M] z |  |']);
	expect(readme).toContain('**2 of 4 items done (50%).**');
	expect(readme).toContain('2 work items are still open: 1 for Linux, 1 for Windows.');
	expect(readme).toContain('"Work items still open" : 2');
	expect(readme).toContain('| M23 Linux | 1 | 1 |');
});
