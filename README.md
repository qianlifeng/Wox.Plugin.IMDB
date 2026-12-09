# Wox.Plugin.IMDB

Search movies and TV series (data and posters from [TMDB](https://www.themoviedb.org/)) from Wox. Rust/WASM plugin.

## Usage

- `imdb <title>` searches TMDB (movies and TV).
- `imdb tt0111161` or `imdb https://www.imdb.com/title/tt0111161/` looks a title up by IMDb ID / link.
- Refinements: **Type** (all / movie / series, `Ctrl+T`, `Cmd+T` on macOS) and **Page** (1-100, `Ctrl+P`, `Cmd+P` on macOS).
- Actions: open on TMDB (default), copy TMDB link (`Ctrl+C`), copy IMDb ID, copy details.
- Results keep a restore record so they can be reopened from Wox's recent results.

## Settings

- `TMDB API key`: a TMDB v3 API key (32 hex characters) or an API Read Access Token. Get one at <https://www.themoviedb.org/settings/api>.

## Plugin tools

Declared in `plugin.json`: `search` (text, type, page) and `details` (IMDb or `tmdb:` id).

## Build

```
make test      # cargo test
make build     # wasm32-wasip1 release build into dist/
make package   # wox.plugin.imdb.wox
```

Requires the `wasm32-wasip1` Rust target (`rustup target add wasm32-wasip1`).
