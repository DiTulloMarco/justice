CARGO ?= cargo

.PHONY: all fmt fmt-check lint test ci build run demo render clean install uninstall

all: ci

fmt:
	$(CARGO) fmt --all

fmt-check:
	$(CARGO) fmt --all -- --check

lint:
	$(CARGO) clippy --workspace --all-targets -- -D warnings

test:
	$(CARGO) test --workspace

ci: fmt-check lint test

build:
	$(CARGO) build --workspace --release

run:
	$(CARGO) run -p justice-app --

demo:
	$(CARGO) run -p justice-app -- new demo --demo

render:
	$(CARGO) run -p justice-app -- render demo -o demo.wav

clean:
	$(CARGO) clean

install:
	scripts/install.sh

uninstall:
	scripts/uninstall.sh
