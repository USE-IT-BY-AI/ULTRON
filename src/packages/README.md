# Packages (`src/packages/`)

Each package here is a **deep module**: substantial implementation hidden behind a small **interface**, placed at a clean **seam**. Import only through a package's **entry points** (its root files), never anything inside its subfolders.

## Layout

```text
src/packages/
  <name>/
    index.ts        # Entry point (public interface at the seam)
    client.ts       # Additional entry point (packages may expose several)
    lib/            # Private implementation (hidden from outside callers)
    tests/          # Co-located tests + fixtures (private subfolder)
```

**Avoid barrel files.** Because every root file is public, expose several small entry points (`index.ts`, `client.ts`, `server.ts`) instead of re-exporting an entire subtree through one giant `index.ts`. Keep entry points focused and delegate work into `lib/` so the module retains real **depth**.

## The four rules

1. **Entry-point seam (`entrypoint-boundary-*`)**: App code and other packages may import only a package's root entry-point files. Anything nested in any subfolder (`lib/`, `tests/`, or any other subfolder) is private implementation and triggers an error if imported from outside.
2. **Intra-package freedom**: Files inside the same package may import each other freely across `lib/` and root entry points, keeping implementation cohesive without ceremony.
3. **Tests through entry points (`tests-through-entrypoints`, `tests-folder-is-private`)**: Files under `<pkg>/tests/` must exercise the module through its public entry points just like external callers—they may import any package's entry points and their own `tests/` fixtures, never internal `lib/` files (not even their own). Non-test files may never import from `tests/`.
4. **No cycles (`no-circular`)**: Dependency cycles across `src/` are forbidden to keep seams directional and easy to reason about.

## Checking boundaries

Run the dependency-cruiser check with:

```bash
npm run lint:boundaries
```
