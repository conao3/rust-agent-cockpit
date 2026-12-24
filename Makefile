.PHONY: install
install:
	pnpm install

.PHONY: dev
dev: install
	COCKPIT_ROOT="$${COCKPIT_ROOT:-$(CURDIR)}" pnpm tauri dev

.PHONY: dev-web
dev-web: install
	pnpm dev

.PHONY: build
build:
	pnpm build
	$(MAKE) -C src-tauri build

.PHONY: test
test:
	$(MAKE) -C src-tauri test
	pnpm test
	pnpm check:agents-contract
	pnpm check:invoke-contract
	pnpm check:forbidden-chars

.PHONY: lint
lint:
	pnpm exec knip
	$(MAKE) -C src-tauri clippy

.PHONY: fmt
fmt:
	nix fmt

.PHONY: clean
clean:
	rm -rf node_modules dist
	$(MAKE) -C src-tauri clean
