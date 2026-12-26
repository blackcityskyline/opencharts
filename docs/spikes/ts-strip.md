# Type stripping for script authoring

Spike for roadmap 56.5b, 2026-12-26. Question: which dependency strips
TypeScript to JavaScript for both the browser sandbox and the server's QuickJS
host, without maintaining two parsers or adding a runtime type checker?

The step requires **types stripped, not checked, at run time** and the same
pure function on both sides. The dependency is compared before adding it; the
measurements below were taken on this checkout before `sucrase` was added to
`package.json`.

## Candidates

| Candidate | Version | License | Package size | Browser/QuickJS fit | Speed on the 9-line TS fixture |
|---|---|---:|---:|---|---:|
| **sucrase** | 3.35.1 | MIT | 1.14 MB unpacked; 206,132 B bundled minified (esbuild) | One pure JS function, synchronous; the same bundle runs in the browser Worker and QuickJS | **0.175 ms/op** (2,000 runs) |
| esbuild-wasm | 0.25.0 | MIT | 12.63 MB unpacked (`npm view`; not installed) | WASM needs async initialisation and is not usable as a synchronous QuickJS host function; would still need a second server parser | not measured (not installed) |
| esbuild (native) | 0.25.x | MIT | 148 KB package + 10.1 MB platform binary | Native binary, not browser/QuickJS; cannot be the shared pure function | 1.072 ms/op |
| typescript compiler | 5.9.3 | Apache-2.0 | 23.4 MB on disk (devDependency already) | Compiler API is huge for the sandbox; not the runtime stripper | 2.217 ms/op |
| oxc / swc | — | — | Rust crates / wasm | Server-only Rust parsers would duplicate the browser stripper and make byte-equality an integration promise instead of one function | not added |

## Decision

Use **sucrase** (`transform(..., { transforms: ["typescript"], disableESTransforms: true })`)
as a production dependency. It is the smallest synchronous JavaScript option,
is already MIT, and its one pure function is bundled unchanged into both the
browser sandbox and the server QuickJS host. That gives byte-identical output
by construction rather than by keeping two implementations in sync.

Sucrase's TypeScript transform is deliberately **erasure only**: it does not
type-check, which is exactly the runtime contract. The MCP `script_check` tool
is a separate, read-only check; it never gates a run.

Enums are lowered to plain objects by our small wrapper before sucrase so the
runtime behaviour is explicit; decorators are refused with a clear error
before transformation. Both are tested against committed golden fixtures
under `src/sdk/__golden__/ts-strip/`.

Bundle cost accepted: about 206 KB minified in the SDK host chunks; the
existing bundle-size budget still applies.
