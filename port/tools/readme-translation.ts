#!/usr/bin/env bun
// Writes the translation block of README.md (between the `translation` markers): how many of the port's UI strings
// reach the display language, and how many of those each VS Code language pack translates.
// Needs upstream/ and the network (Open VSX); run after a change to the strings that go through app/src/nls.rs:
// bun port/tools/readme-translation.ts
// shortcut: a port UI string is a Rust string literal of app/src (tests left out) or a reference command palette or
// nlsKeys title that equals an upstream `localize` message; strings built with format! are not counted.
import { existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, relative } from 'node:path';
import { vscodeSrc } from './vscode-src.ts';

const root = join(import.meta.dir, '../..');
const version = JSON.parse(readFileSync(join(vscodeSrc, 'package.json'), 'utf8')).version;
// build/lib/i18n.ts `defaultLanguages` then `extraLanguages`, by their language pack ids.
const packIds = ['zh-hant', 'zh-hans', 'ja', 'ko', 'de', 'fr', 'es', 'ru', 'it', 'pt-BR', 'tr', 'cs', 'pl'];

const index = upstreamIndex();
const ported = portStrings();
const routed = [...ported.values()].filter(string => string.routed);
const packs = await Promise.all(packIds.map(languagePack));

const lines = [
	`**${routed.length} of ${ported.size} UI strings of the port go through the display language (${Math.floor((routed.length / ported.size) * 100)}%).** The port takes its translations from the language packs of the ${packIds.length} languages VS Code ${version} ships, the latest on Open VSX. The rest of the UI shows English in every language. A UI string is a string the port shows that equals one of upstream's \`localize\` messages.`,
	'',
	'| Language | Pack | Translated |',
	'|---|---|---|',
];
for (const pack of packs) {
	const translated = routed.filter(string => string.keys.some(key => pack.contents[key.module]?.[key.key])).length;
	lines.push(`| ${pack.name} (${pack.locale}) | ${pack.version} | ${bar(translated, ported.size)} |`);
}

const readmePath = join(root, 'README.md');
const readme = readFileSync(readmePath, 'utf8');
const start = '<!-- translation:start -->';
const end = '<!-- translation:end -->';
if (!readme.includes(start) || !readme.includes(end)) {
	throw new Error(`README.md has no ${start} ... ${end} block`);
}
writeFileSync(readmePath, readme.slice(0, readme.indexOf(start) + start.length) + '\n' + lines.join('\n') + '\n' + readme.slice(readme.indexOf(end)));

// English message to its `localize` calls, as app/build.rs indexes src/vs.
function upstreamIndex() {
	const call = /\blocalize2?\(\s*(?:'([^']+)'|"([^"]+)"|\{\s*key:\s*['"]([^'"]+)['"](?:[^{}]|\{[^{}]*\})*\})\s*,\s*(?:"((?:[^"\\\n]|\\.)*)"|'((?:[^'\\\n]|\\.)*)'|`((?:[^`\\]|\\.)*)`)/g;
	const src = join(vscodeSrc, 'src');
	const messages = new Map<string, { module: string; key: string }[]>();
	for (const file of files(join(src, 'vs'), '.ts')) {
		const module = relative(src, file).replace(/\.ts$/, '').replaceAll('\\', '/');
		for (const match of readFileSync(file, 'utf8').matchAll(call)) {
			const key = match[1] ?? match[2] ?? match[3];
			const message = unescape(match[4] ?? match[5] ?? match[6]);
			const keys = messages.get(message) ?? [];
			keys.push({ module, key });
			messages.set(message, keys);
		}
	}
	return messages;
}

// The port's UI strings by English text: whether a call of app/src/nls.rs looks them up, and the keys it can find.
function portStrings() {
	const strings = new Map<string, { routed: boolean; keys: { module: string; key: string }[] }>();
	const add = (english: string, routed: boolean, key?: string) => {
		const keys = key ? [split(key)] : index.get(english);
		if (!keys) {
			return;
		}
		const seen = strings.get(english);
		if (!seen || (routed && !seen.routed)) {
			strings.set(english, { routed, keys });
		}
	};
	const reference = JSON.parse(readFileSync(join(root, 'native/crates/app/src/command_palette/reference-commands.json'), 'utf8'));
	for (const item of reference.commandPalette) {
		for (const field of ['title', 'category']) {
			if (item[field]) {
				add(item[field], true, item[`${field}Key`]);
			}
		}
	}
	for (const scope of Object.values<Record<string, string>>(reference.nlsKeys)) {
		for (const [english, key] of Object.entries(scope)) {
			add(english, true, key);
		}
	}
	const literal = /"((?:[^"\\\n]|\\.)*)"/g;
	const lookup = /\b(?:localize_key|localize_in|main_label)\(/g;
	for (const file of files(join(root, 'native/crates/app/src'), '.rs')) {
		if (/(^|\/)tests?(\.rs|\/)/.test(relative(root, file))) {
			continue;
		}
		const text = readFileSync(file, 'utf8').split(/#\[cfg\(test\)\]\s*mod /)[0];
		const routedSpans: [number, number][] = [];
		for (const match of text.matchAll(lookup)) {
			routedSpans.push([match.index, closingParen(text, match.index + match[0].length)]);
		}
		for (const match of text.matchAll(literal)) {
			const english = unescape(match[1]);
			const span = routedSpans.find(([from, to]) => match.index > from && match.index < to);
			const key = span && text.slice(span[0], span[1]).match(/Some\("([^"]+#[^"]+)"\)/)?.[1];
			add(english, span !== undefined, key);
		}
	}
	return strings;
}

async function languagePack(id: string) {
	const cache = join(tmpdir(), 'rscode-language-packs');
	mkdirSync(cache, { recursive: true });
	const latest = await (await openVsx(`https://open-vsx.org/api/MS-CEINTL/vscode-language-pack-${id}`)).json();
	const vsix = join(cache, `${id}-${latest.version}.vsix`);
	if (!existsSync(vsix)) {
		writeFileSync(vsix, new Uint8Array(await (await openVsx(latest.files.download)).arrayBuffer()));
	}
	const manifest = JSON.parse(unzip(vsix, 'extension/package.json'));
	const localization = manifest.contributes.localizations[0];
	const main = localization.translations.find((translation: { id: string }) => translation.id === 'vscode').path.replace(/^\.\//, '');
	const contents: Record<string, Record<string, string>> = JSON.parse(unzip(vsix, `extension/${main}`)).contents;
	return { name: localization.localizedLanguageName, locale: localization.languageId, version: manifest.version, contents };
}

async function openVsx(url: string) {
	const response = await fetch(url);
	if (!response.ok) {
		throw new Error(`${url}: ${response.status}`);
	}
	return response;
}

function unzip(archive: string, path: string) {
	const run = Bun.spawnSync(['unzip', '-p', archive, path]);
	if (run.exitCode !== 0) {
		throw new Error(`unzip -p ${archive} ${path}: ${run.stderr}`);
	}
	return run.stdout.toString();
}

function closingParen(text: string, from: number) {
	let depth = 1;
	let inString = false;
	for (let i = from; i < text.length; i++) {
		const char = text[i];
		if (inString) {
			if (char === '\\') {
				i++;
			} else if (char === '"') {
				inString = false;
			}
		} else if (char === '"') {
			inString = true;
		} else if (char === '(') {
			depth++;
		} else if (char === ')' && --depth === 0) {
			return i;
		}
	}
	return text.length;
}

function split(key: string) {
	const [module, name] = key.split('#');
	return { module, key: name };
}

function unescape(literal: string) {
	return literal.replace(/\\(u\{([0-9a-fA-F]+)\}|u([0-9a-fA-F]{4})|x([0-9a-fA-F]{2})|.)/g, (_, escape, braced, hex4, hex2) => {
		const code = braced ?? hex4 ?? hex2;
		if (code) {
			return String.fromCodePoint(parseInt(code, 16));
		}
		return { n: '\n', t: '\t', r: '\r', '0': '\0' }[escape as string] ?? escape;
	});
}

function files(folder: string, extension: string): string[] {
	const found: string[] = [];
	for (const entry of readdirSync(folder, { withFileTypes: true })) {
		const path = join(folder, entry.name);
		if (entry.isDirectory()) {
			found.push(...files(path, extension));
		} else if (entry.name.endsWith(extension)) {
			found.push(path);
		}
	}
	return found;
}

function bar(done: number, all: number) {
	const percent = Math.floor((done / all) * 100);
	const filled = Math.floor(percent / 5);
	return `\`${'█'.repeat(filled)}${'░'.repeat(20 - filled)}\` ${percent}%`;
}
