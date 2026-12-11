.PHONY: install game compile-game api test coverage lint format serve local-serve release game-skip-menu

install:
	uv sync --project apps/game --all-groups

game:
	uv run --project apps/game python -m elemental_game.main


game-skip-menu:
	uv run --project apps/game python -m elemental_game.main --skip-menu

compile-game:
	@set -eu; \
	version_file=apps/game/src/elemental_game/VERSION; \
	trap 'rm -f "$$version_file"' EXIT; \
	ELEMENTAL_GAME_VERSION="$$(git describe --tags --exact-match HEAD 2>/dev/null || printf '0.0.0+dev')" \
		uv run --project apps/game python -c 'import os; open("apps/game/src/elemental_game/VERSION", "w").write(os.environ["ELEMENTAL_GAME_VERSION"] + "\n")'; \
	uv run --project apps/game --with pyinstaller pyinstaller --noconfirm --clean --onefile --windowed --name ElementalKeep --icon apps/game/src/elemental_game/assets/icon.ico --paths apps/game/src --collect-all elemental_game apps/game/src/elemental_game/main.py

api:
	cargo run --manifest-path services/api/Cargo.toml

test:
	uv run --project apps/game pytest -c apps/game/pyproject.toml tests
	cargo test --manifest-path services/api/Cargo.toml

coverage:
	uv run --project apps/game pytest -c apps/game/pyproject.toml tests --cov=elemental_game --cov-report=term-missing
	cargo test --manifest-path services/api/Cargo.toml

lint:
	uv run --project apps/game ruff check apps/game tests
	cargo fmt --manifest-path services/api/Cargo.toml --check
	cargo clippy --manifest-path services/api/Cargo.toml --all-targets -- -D warnings

format:
	uv run --project apps/game ruff format apps/game tests
	cargo fmt --manifest-path services/api/Cargo.toml

serve:
	docker compose up -d --build

local-serve:
	docker compose -f docker-compose.local.yml up --build


release:
	@git fetch origin --tags --force
	@read -p "Enter release tag (e.g. v1.0.0 or ev1.0.0): " tag; \
	if [ -z "$$tag" ]; then \
		echo "Error: tag cannot be empty"; \
		exit 1; \
	fi; \
	case "$$tag" in \
		ev*) expected_branch="experimental" ;; \
		*) expected_branch="main" ;; \
	esac; \
	current_branch=$$(git branch --show-current); \
	if [ "$$current_branch" != "$$expected_branch" ]; then \
		echo "Error: tag '$$tag' requires branch '$$expected_branch', but you're on '$$current_branch'."; \
		exit 1; \
	fi; \
	if git rev-parse -q --verify "refs/tags/$$tag" >/dev/null || \
	   git ls-remote --exit-code --tags origin "refs/tags/$$tag" >/dev/null 2>&1; then \
		echo "Error: tag '$$tag' already exists locally or remotely."; \
		exit 1; \
	fi; \
	git tag "$$tag" && \
	git push origin "$$tag"
