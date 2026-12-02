# es-module-lexer 1.7.0

The release checker uses the JavaScript build published by Guy Bedford under the MIT license. The upstream `package/dist/lexer.asm.js` is stored byte-for-byte as `lexer.mjs`, with the extension declaring an ES module independently of the checkout's package configuration. The upstream `package/LICENSE` is also preserved byte-for-byte. [Upstream source revision](https://github.com/guybedford/es-module-lexer/tree/dceaab846b11fbd77b39056088a734d9f774b070) · [npm version metadata](https://registry.npmjs.org/es-module-lexer/1.7.0) · [npm release archive](https://registry.npmjs.org/es-module-lexer/-/es-module-lexer-1.7.0.tgz)

| Object | Digest |
|---|---|
| npm archive, registry SHA-512 integrity | `sha512-jEQoCwk8hyb2AZziIOLhDqpm5+2ww5uIE6lkO/6jcOCusfk6LhMHpXXfBLXTZ7Ydyt0j4VoUQv6uGNYbdW+kBA==` |
| `lexer.mjs`, SHA-256 | `11c73b8379b531f2b77ffd89c75ca720ecf7059ab15bdc71da66ee22f3fc9ae7` |
| `LICENSE`, SHA-256 | `fecc38b5e10d889686b3862e7ade17e8b3e5c94b24b7256b05a354d8524b3274` |

The checker loads the verified parser bytes and passes each UI file's text to `parse`. It reports static import/re-export requests and literal dynamic imports, including requests inside template substitutions. A computed dynamic specifier or ambiguous escaped path fails the release check. The parser runs in the build tool process and is separate from the shipped UI.
