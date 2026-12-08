# Demo

## Event-sourced (server)

    make serve        # starts PostgreSQL in podman, then the server
    open http://127.0.0.1:3000

Pressing **Execute** appends an `ExecutionTaskCommand` event. The worker picks it
up, runs the task in podman and appends `TaskProgress` events (step x/n, what is
happening, and an ETA based on the last successful run of the same task),
`TaskOutputLog` events (every build and run log line) and finally one `TaskResult`. The page shows the raw event log next to
the executions, which are computed only by folding those events.

The same through the API:

    curl -XPOST localhost:3000/api/commands/execute-task \
         -H 'content-type: application/json' -d '{"task_name": "fhir2pdf"}'
    curl localhost:3000/api/events

## Tasks

A `TASK-DEFINITION.yaml` is a list of tasks that run in order, one step each.
Every task writes a dataset named by its `id`; later tasks name it in `inputs`.

| type              | does                                                         | network |
|-------------------|--------------------------------------------------------------|---------|
| `GatherData`      | `local` data root, `fhir_search` (follows paging), `http_get` | herald  |
| `ExecInContainer` | podman; inputs at `/data/input/<id>` (read-only), results to `/data/output` | none |
| `UploadData`      | `http_put` of every input file, writes `uploads.json` receipt | herald  |

- **fhir2pdf**: local patient bundles → one PDF per patient.
- **patient-report**: 100 patients from the FHIR server + report parameters from
  the config API → `statistics.json` (counts below `min_cell_size` suppressed)
  → `report.pdf` → uploaded to the report store. Needs the demo services:

      make services     # Blaze FHIR server (150 synthetic patients) :8080,
                        # config API :8081, report store :8082
      make serve        # then execute patient-report in the browser

  Uploaded reports: http://127.0.0.1:8082/reports/

## Login and access control

    make auth         # Keycloak :8180 + oauth2-proxy :4180 (demo/auth/)
    make serve-auth   # herald with token checks and demo/auth/acl.yaml
    open http://127.0.0.1:4180

Logins (password = username):

| user  | role                         | may                                             |
|-------|------------------------------|-------------------------------------------------|
| alice | researcher, site Heidelberg  | run fhir2pdf and patient-report                 |
| carol | researcher, site Frankfurt   | run fhir2pdf only                               |
| bob   | viewer                       | watch, download final results (not raw data)    |
| ada   | admin                        | everything, including raw gathered data         |
| dave  | none                         | nothing                                         |

oauth2-proxy handles the login and passes the access token on. The herald
checks the token's signature against Keycloak itself, so going around the
proxy to :3000 does not help. Then it evaluates `demo/auth/acl.yaml`: each rule
lists actions (`tasks:read`, `tasks:execute`, `events:read`, `outputs:read`)
and a [CEL](https://cel.dev) expression over `claims`, `action` and
`resource`. Who started a task is recorded in its `ExecutionTaskCommand`.

API access with a token:

    TOKEN=$(curl -s -d grant_type=password -d client_id=heralds \
      -d client_secret=heralds-demo-secret -d username=alice -d password=alice \
      http://127.0.0.1:8180/realms/datacastle/protocol/openid-connect/token | jq -r .access_token)
    curl -H "Authorization: Bearer $TOKEN" http://127.0.0.1:4180/api/me

## Direct (no database)

    make run-demo     # or: make demo  for the narrated walkthrough
    cargo run -- run demo/tasks/patient-report --data-root demo/data --output demo/output/report

## Layout

- `tasks/<task>/` — one folder per task: `TASK-DEFINITION.yaml`, plus an optional
  `Containerfile` that gets built and tagged as `oci_image`.
- `data/` — local data root. An input selection resolves to
  `data/<data_source>/<version>/<data_path>` and is mounted read-only at
  `/data/input/<name>`.
- `output/` — mounted at `/data/output`. The server writes each execution to
  `output/<command id>/`, `make run-demo` to `output/local/`, the show to
  `output/theater/` (all git-ignored).
