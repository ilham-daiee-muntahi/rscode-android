import { expect, test } from 'bun:test';
import { isEnvFile, typedName, variableNames } from './lib.js';

test('the name typed where code reads the environment', () => {
	expect(typedName('const url = process.env.DATA', false)).toBe('DATA');
	expect(typedName('import.meta.env.', false)).toBe('');
	expect(typedName('os.environ.get("KEY', false)).toBe('KEY');
	expect(typedName('let key = std::env::var("AP', false)).toBe('AP');
	expect(typedName('os.Getenv("', false)).toBe('');
	expect(typedName('const x = process.DATA', false)).toBeUndefined();
	expect(typedName('`${', false)).toBeUndefined();
	expect(typedName('URL=http://${HO', true)).toBe('HO');
});

test('the variables of a .env file', () => {
	const text = 'export API_KEY=abc\n# COMMENTED=1\nMULTI="line one\nFAKE=inside the quotes"\nempty=\nWITH.DOT=1 # note\n';
	expect(variableNames(text)).toEqual(['API_KEY', 'MULTI', 'empty', 'WITH.DOT']);
});

test('the files dotenv reads', () => {
	expect(['.env', '.env.local', '.envrc', 'env', 'prod.env'].map(isEnvFile)).toEqual([true, true, false, false, false]);
});
