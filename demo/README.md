# Demo

Runs the `fhir2pdf` task on synthetic FHIR bundles with podman:

    cargo run -- run demo/tasks/fhir2pdf --data-root demo/data --output demo/output

- `tasks/<task>/` — one folder per task: `TASK-DEFINITION.yaml`, plus an optional
  `Containerfile` that gets built and tagged as `oci_image`.
- `data/` — local data root. An input selection resolves to
  `data/<data_source>/<version>/<data_path>` and is mounted read-only at
  `/data/input/<name>`.
- `output/` — mounted at `/data/output` (git-ignored).
