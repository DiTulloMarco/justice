CARGO ?= cargo

.PHONY: all texts fmt fmt-check lint test ci build run demo render clean install uninstall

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

# The translators' template, languages/justice.pot, after a text was added or changed.
texts:
	JUSTICE_UPDATE_TEXTS=1 $(CARGO) test -p justice-i18n --test template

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
