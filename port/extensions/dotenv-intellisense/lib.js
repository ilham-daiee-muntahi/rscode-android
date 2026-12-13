// The parts of the completion provider that need no vscode API (lib.test.ts).

// The calls and members that read an environment variable, ending where its name starts: JavaScript and TypeScript
// (Node, Vite, Deno, Bun), Python, Ruby, Go, Rust and PHP.
const lookups = [
	/process\.env\.$/,
	/process\.env\[\s*["'`]$/,
	/import\.meta\.env\.$/,
	/Deno\.env\.get\(\s*["'`]$/,
	/Bun\.env\.$/,
	/os\.environ\[\s*["']$/,
	/os\.(?:environ\.get|getenv)\(\s*["']$/,
	/ENV(?:\[|\.fetch\()\s*["']$/,
	/os\.(?:Getenv|LookupEnv)\(\s*"$/,
	/(?:env::var(?:_os)?|env!|option_env!)\(\s*"$/,
	/(?:getenv|env)\(\s*["']$/,
	/\$_(?:ENV|SERVER)\[\s*["']$/,
];
// A .env file expands `${NAME}`.
const expansion = /\$\{$/;

// The variable name typed so far when the text before the cursor reads an environment variable, else undefined.
function typedName(linePrefix, inEnvFile) {
	const [name] = /\w*$/.exec(linePrefix);
	const before = linePrefix.slice(0, linePrefix.length - name.length);
	const reads = inEnvFile ? expansion.test(before) : lookups.some(lookup => lookup.test(before));
	return reads ? name : undefined;
}

// dotenv's parser (motdotla/dotenv lib/main.js LINE): a quoted value may span lines and hold `=`.
const line = /(?:^|^)\s*(?:export\s+)?([\w.-]+)(?:\s*=\s*?|:\s+?)(\s*'(?:\\'|[^'])*'|\s*"(?:\\"|[^"])*"|\s*`(?:\\`|[^`])*`|[^#\r\n]+)?\s*(?:#.*)?(?:$|$)/gm;

function variableNames(text) {
	return [...text.matchAll(line)].map(match => match[1]);
}

// `.env`, `.env.local`, `.env.production`: the files dotenv and its loaders read.
function isEnvFile(name) {
	return name === '.env' || name.startsWith('.env.');
}

module.exports = { typedName, variableNames, isEnvFile };
