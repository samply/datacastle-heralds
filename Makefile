# Uses `cargo +stable` when rustup has no default toolchain configured.
CARGO ?= $(shell rustup default >/dev/null 2>&1 && echo cargo || echo cargo +stable)
BIN   := target/debug/datacastle-heralds

.PHONY: all build run-demo demo clean

all: build

build:
	$(CARGO) build

# Runs the fhir2pdf demo task without the show.
run-demo: build
	$(BIN) run demo/tasks/fhir2pdf --data-root demo/data --output demo/output

# Narrated walkthrough. AUTO=1 advances on its own, SPEED=0 skips typing effects.
demo: build
	BIN=$(BIN) demo/theater.sh

clean:
	$(CARGO) clean
	rm -rf demo/output
