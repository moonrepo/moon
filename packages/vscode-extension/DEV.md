# Development commands

- https://code.visualstudio.com/api/get-started/your-first-extension#developing-the-extension
- `F5` to start debugging the extension

## Dependencies

The extension is packaged without `node_modules` (`--no-dependencies`), so all of its code must be
bundled into `cjs/index.cjs`. `vp pack` doesn't bundle `dependencies`, so add packages that are
imported at runtime to `devDependencies` instead.
