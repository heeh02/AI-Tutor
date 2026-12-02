// Read module requests from source text. No module in the input is imported,
// linked, or evaluated. The lexer is a local, independently pinned dependency.
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';

const lexerURL = new URL('../vendor/es-module-lexer/lexer.mjs', import.meta.url);
const lexerSHA256 = '11c73b8379b531f2b77ffd89c75ca720ecf7059ab15bdc71da66ee22f3fc9ae7';

async function loadLexer() {
    const bytes = readFileSync(lexerURL);
    if (createHash('sha256').update(bytes).digest('hex') !== lexerSHA256) {
        throw new Error('vendored es-module-lexer 1.7.0 SHA-256 mismatch');
    }
    // Import exactly the verified bytes, without a second filesystem lookup.
    return import('data:text/javascript;base64,' + bytes.toString('base64'));
}

function importsFor(parse, name, source) {
    let records;
    try {
        [records] = parse(source, name);
    } catch (error) {
        const where = Number.isInteger(error.idx) ? ` at source offset ${error.idx}` : '';
        throw new Error(`${name}: could not parse ES module requests${where}`);
    }
    const specifiers = [];
    for (const record of records) {
        if (record.t === 3) continue; // import.meta identifies the current module.
        const raw = source.slice(record.s, record.e);
        let specifier = record.n;
        // v1.7 reports template literals as expressions. A no-substitution
        // template with no escapes has an unambiguous literal module name.
        if (specifier === undefined && raw.startsWith('`') && raw.endsWith('`')) {
            const template = raw.slice(1, -1);
            if (!template.includes('`') && !template.includes('${') && !template.includes('\\')) {
                specifier = template;
            }
        }
        if (typeof specifier !== 'string') {
            throw new Error(`${name}: computed dynamic module imports are not in the frozen asset inventory`);
        }
        if (raw.includes('\\')) {
            throw new Error(`${name}: module path must be a plain literal without escapes`);
        }
        specifiers.push(specifier);
    }
    return specifiers;
}

try {
    const modules = JSON.parse(readFileSync(0, 'utf8'));
    if (!Array.isArray(modules)) throw new Error('expected an array of [module name, source] pairs');
    const { parse } = await loadLexer();
    const seen = new Set();
    const graph = modules.map((row) => {
        if (!Array.isArray(row) || row.length !== 2 || !row.every((value) => typeof value === 'string')) {
            throw new Error('invalid module input');
        }
        const [name, source] = row;
        if (!name || name.length > 1024 || /[\u0000-\u001f\u007f]/u.test(name) || seen.has(name)) {
            throw new Error('invalid or duplicate module name');
        }
        seen.add(name);
        return [name, importsFor(parse, name, source)];
    });
    process.stdout.write(JSON.stringify(graph) + '\n');
} catch (error) {
    process.stderr.write(error.message + '\n');
    process.exitCode = 1;
}
