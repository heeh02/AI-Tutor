# Three.js — pinned local distribution

Version: **0.180.0 / r180**. License: MIT (see `LICENSE`).

These unmodified build files were downloaded from the official Three.js repository:

- https://raw.githubusercontent.com/mrdoob/three.js/r180/build/three.module.min.js
- https://raw.githubusercontent.com/mrdoob/three.js/r180/build/three.core.min.js
- https://raw.githubusercontent.com/mrdoob/three.js/r180/LICENSE

Version verified against https://raw.githubusercontent.com/mrdoob/three.js/r180/package.json.
The renderer imports only these local modules. It does not use a runtime CDN,
remote assets, telemetry, or a package install script.

SHA-256:

```text
E2B5EE6BCCD38FD6D8A2428546B83C5F2426D84B152EF82BE8055556E3B40EB6  three.module.min.js
61BA0DF005B05991361D040D8FF670E1AADFD0CE7AEEBD1FDB0725957A8957DE  three.core.min.js
BFE119EA4FD413F5F7CA3FCD63ADB0C4A073ED39DAA2FE7D3E6B769E21272601  LICENSE
```

The local GLB pipeline also uses these r180 modules:

- https://raw.githubusercontent.com/mrdoob/three.js/r180/examples/jsm/loaders/GLTFLoader.js
- https://raw.githubusercontent.com/mrdoob/three.js/r180/examples/jsm/utils/BufferGeometryUtils.js

Only their local import paths were adapted to this flat vendor directory. The same MIT license applies.

```text
30531AE54B775554EF082D5E7621DB4B04511C05B95B7AA5C539DB5CBB7698AD  GLTFLoader.js
018B6EC0DCBBAAEA7D68B02D8D1162AB37783B9DBD4CC85FDBC35506690A993EA  BufferGeometryUtils.js
```
