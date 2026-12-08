# Uses `cargo +stable` when rustup has no default toolchain configured.
CARGO ?= $(shell rustup default >/dev/null 2>&1 && echo cargo || echo cargo +stable)
BIN   := target/debug/datacastle-heralds

DB_CONTAINER := datacastle-postgres
DATABASE_URL ?= postgres://datacastle:datacastle@127.0.0.1:5432/datacastle
export DATABASE_URL

.PHONY: all build run-demo demo browser-demo download-logos db db-stop services services-stop auth auth-stop serve serve-auth clean

all: build

build:
	$(CARGO) build

# Runs the fhir2pdf demo task without the show.
run-demo: build
	$(BIN) run demo/tasks/fhir2pdf --data-root demo/data --output demo/output/local

# Narrated walkthrough. AUTO=1 advances on its own, SPEED=0 skips typing effects.
demo: build
	BIN=$(BIN) demo/theater.sh

# Guided tour in a visible Chromium (needs: apt-get install python3-selenium chromium-driver,
# and the stack: make services auth serve-auth). SPEED=0.5 is faster, STEP=1 waits for Enter.
browser-demo:
	python3 demo/browser-theater.py --speed $(or $(SPEED),1) $(if $(STEP),--step)

# Logos for the pitch title slide, fetched from the institutions' websites.
# They are not ours to redistribute, so they stay out of git (see .gitignore).
LOGOS := pitch/logos
download-logos:
	mkdir -p $(LOGOS)
	curl -fsSL -o $(LOGOS)/idmkd.svg      https://idmcd.de/idmcd-logo-en.svg
	curl -fsSL -o $(LOGOS)/goethe-uni.svg https://idmcd.de/GU-Logo.svg
	curl -fsSL -o $(LOGOS)/umm.svg        https://www.umm.de/fileadmin/layouts/common/imgs/logos/logo_umm.svg
	@file $(LOGOS)/*

# Local PostgreSQL event store in podman (data is lost when the container is removed).
db:
	@podman container exists $(DB_CONTAINER) && podman start $(DB_CONTAINER) >/dev/null || \
	  podman run -d --name $(DB_CONTAINER) \
	    -e POSTGRES_USER=datacastle -e POSTGRES_PASSWORD=datacastle -e POSTGRES_DB=datacastle \
	    -p 127.0.0.1:5432:5432 docker.io/library/postgres:18 >/dev/null
	@until podman exec $(DB_CONTAINER) pg_isready -h 127.0.0.1 -U datacastle -q; do sleep 0.5; done
	@echo "event store ready: $(DATABASE_URL)"

db-stop:
	podman rm -f $(DB_CONTAINER)

# External systems for the patient-report task: FHIR server (seeded with
# 150 synthetic patients), parameter config API and report store.
COMPOSE ?= podman-compose
SERVICES := $(CURDIR)/demo/services/compose.yaml

services:
	$(COMPOSE) -f $(SERVICES) up -d
	@printf 'waiting for the FHIR server'; \
	  until curl -sf http://127.0.0.1:8080/health >/dev/null; do printf .; sleep 1; done; echo
	@python3 -I demo/services/fhir-seed/generate.py 150 \
	  | curl -sf -X POST -H 'Content-Type: application/fhir+json' --data-binary @- \
	      http://127.0.0.1:8080/fhir -o /dev/null
	@echo "FHIR server seeded: $$(curl -sf 'http://127.0.0.1:8080/fhir/Patient?_summary=count' | python3 -c 'import json,sys; print(json.load(sys.stdin)["total"])') patients"

services-stop:
	$(COMPOSE) -f $(SERVICES) down

# Keycloak (:8180, demo logins) and oauth2-proxy (:4180) in front of the herald.
AUTH := $(CURDIR)/demo/auth/compose.yaml

auth:
	$(COMPOSE) -f $(AUTH) build
	$(COMPOSE) -f $(AUTH) up -d keycloak
	@printf 'waiting for Keycloak'; \
	  until curl -sf http://127.0.0.1:8180/realms/datacastle/.well-known/openid-configuration >/dev/null; \
	  do printf .; sleep 1; done; echo
	$(COMPOSE) -f $(AUTH) up -d oauth2-proxy
	@echo "log in at http://127.0.0.1:4180 (alice, carol, bob, ada, dave; password = username)"

auth-stop:
	$(COMPOSE) -f $(AUTH) down

# Web server + worker on http://127.0.0.1:3000
serve: build db
	$(BIN) serve

# Same, but with token authentication and the ACL in demo/auth/acl.yaml.
# Use it through oauth2-proxy: http://127.0.0.1:4180
serve-auth: build db
	$(BIN) serve --acl demo/auth/acl.yaml

clean:
	$(CARGO) clean
	rm -rf demo/output
