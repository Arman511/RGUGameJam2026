# Elemental Keep API

## Run the server

From the repository root, install dependencies and start a development server:

```sh
uv sync --all-packages --all-groups
uv run --project services/api uvicorn elemental_api.main:app --reload --host 127.0.0.1 --port 8000
```

The API is available at `http://127.0.0.1:8000`; check that it is running at
`http://127.0.0.1:8000/health`. The interactive API docs are available at
`/docs` when enabled.
`/api/v1/version` reads the latest stable release tag from GitHub and caches it
for five minutes. The game uses this endpoint to offer an update and link
directly to that GitHub release. If GitHub is temporarily unavailable, the
endpoint returns HTTP 503 and the game skips the check without blocking startup.

You can also run the API in Docker from the repository root with
`make local-serve`. This builds the local image, publishes port 8000, and keeps
the database in `./.local/elemental_api_data`. Stop it with Ctrl+C. The
deployment-oriented `make serve` command uses `docker-compose.yml` and expects
the external `zoraxy_proxy` Docker network to exist.

Release builds compile the API on native AMD64 and ARM64 runners in parallel
and publish a single multi-platform image. BuildKit stores architecture-specific
dependency caches in the registry as `buildcache-amd64` and `buildcache-arm64`;
the first build and builds after base image or dependency changes may take longer.

To point a game client at this server, set its
`ELEMENTAL_KEEP_API_BASE_URL` to the server's base URL (for example,
`http://127.0.0.1:8000`). See the root [README](../../README.md) for configuring
the game client.

## API overview

The API uses SQLAlchemy ORM models and Alembic migrations. On server startup,
the API applies all pending migrations to the configured database.

The root URL serves the live Jinja2 leaderboard, styled with Bootstrap. The
`/download` page directs players to the latest game release on GitHub, the
`/register` page lets players create an account using the registration API,
`/privacy` publishes the privacy policy, and `/account/delete` lets a player
reauthenticate and deletes their account and associated records.
CSS and JavaScript are served from `/static/`; the leaderboard refreshes scores
every seven seconds and supports searching by player/run ID, sorting by score
fields, and switching between light and dark themes. CORS allows
`https://elemental-keep.armandev.co.uk` and local `localhost`/`127.0.0.1`
development origins. WebSocket handshakes use the same origin allowlist. The versioned
`/api/v1/matches` WebSocket endpoint creates six-character rooms, joins the
second player, relays validated match actions and wave status, and broadcasts
the winner when a player reports defeat. Rooms are held in memory and are
removed when a match ends or a player disconnects; active matches do not
survive an API server restart.
`ELEMENTAL_MATCH_LIMIT` controls how many rooms may be hosted at once (default
100). Additional hosts wait in a first-in, first-out queue and receive a room
when a slot opens. `ELEMENTAL_MATCH_JOIN_TIMEOUT_SECONDS` controls how long a
host room waits for player 2 before it expires (default 120 seconds).

Set `ELEMENTAL_API_DB_PATH` to select the SQLite database file. To inspect or
apply migrations manually from this directory:

```sh
uv run alembic current
uv run alembic upgrade head
uv run alembic history
```

Create a new schema change with `uv run alembic revision -m "describe change"`
and edit the generated revision before deploying it. Never edit a migration
that has already been applied; add a new revision instead.

New account passwords must be 8–128 characters and include an uppercase
letter, a lowercase letter, a number, and a symbol. Existing accounts can
continue logging in with their current password.

The admin API provides `GET /api/v1/admin/users` (paginated with `offset` and
`limit`) and `DELETE /api/v1/admin/users/{user_id}`. Both require the
`X-Admin-Token` header. Generate a 256-bit token with `openssl rand -hex 32`
and set `ELEMENTAL_API_ADMIN_TOKEN` to that value in `.env` or the server
environment before starting Compose. Leaving it unset or empty disables the
admin endpoints, which then return HTTP 503. The configured token remains
unchanged across container restarts until you replace it and recreate the
container. Deleting a user also removes their submitted scores and
authentication tokens.

Score submissions use `time_survived` (seconds) and `wave_number`. The game
client maps its existing local leaderboard fields, `survival_time` and
`final_wave`, to those API fields. Leaderboards rank runs by survival time,
enemies defeated, then wave reached, all descending.
The leaderboard API also supports server-side search by player or run ID,
sorting, offset-based pagination, and submission-time filters for the last
hour, day, week, month, year, a custom inclusive UTC date range, or all time.
Custom ranges require both `start_date` and `end_date` in `YYYY-MM-DD` format;
the end date cannot be in the future.

The application logs method and path for unhandled errors. The web server and hosting
provider may also retain connection records, including the player's IP address, according
to their settings.

Successful logins remove expired and revoked authentication tokens. Database
indexes support token clean-up, per-user token lookups, and leaderboard ranking.
