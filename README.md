# flagenetes

Dead simple feature flags for Kubernetes. Flags are bools, ints, floats and strings
in a ConfigMap, so there's no server or database to run.

```yaml
apiVersion: v1
kind: ConfigMap
metadata:
  name: the-flags
data:
  new-scheduler: "true"
  max-workers: "8"
  sample-rate: "0.25"
  log-level: "debug"
```

## Use it from Rust

```toml
[dependencies]
flagenetes = { git = "https://github.com/the-gigi/flagenetes", default-features = false }
```

```rust
use flagenetes::Flagenetes;

let flags = Flagenetes::new("the-namespace", "the-flags").await;

let flag = flags
    .get_bool("new-scheduler")
    .with_env_fallback("ENABLE_NEW_SCHEDULER") // optional
    .with_default(true);                       // optional, otherwise false
// flag.value:  the value to use, always valid
// flag.source: ConfigMap, Env or Default
// flag.error:  what went wrong, if anything did

flags.set_bool("new-scheduler", true).await?;
flags.unset("new-scheduler").await?;
```

There's also `get_int`/`set_int` (`i64`), `get_float`/`set_float` (`f64`) and
`get_string`/`set_string`.

Reads come from memory and a background watch keeps that copy current, so they're
fast and need no `await`. Everyone using the same ConfigMap shares its flags: a
change reaches other pods as soon as their watch delivers it.

### Where a value comes from

1. The ConfigMap, if it has the key.
2. The environment variable you name in `with_env_fallback`, if any.
3. The default you pass to `with_default`, or else `false`, `0` or `""`.

| Situation | You get |
|---|---|
| The key isn't set anywhere | The default, no error |
| The value isn't the right type | The default and an error |
| The ConfigMap doesn't exist | It's treated as empty, and the first set creates it |
| The API is unreachable after a load | The last known value and an error |
| The API is unreachable before any load | The default and an error |

A bad ConfigMap value, or a ConfigMap that was never loaded, doesn't fall through to
the environment: the ConfigMap is meant to win, so guessing could be wrong.

Keys can use letters, digits, `-`, `_` and `.`. Bools are `true` or `false` in any case.
In an environment variable they can also be `1`/`0`, `yes`/`no` or `on`/`off`.
Floats must be finite, so `NaN` and `inf` are errors.

If you read a flag in several places, wrap the chain in a function so its fallback and
default stay in one place.

### Try it

[examples](examples/README.md) has a walkthrough that creates a kind cluster and runs the
same app in a pod and on your machine.

## Command line

```sh
cargo install --git https://github.com/the-gigi/flagenetes
export FLAGENETES_NAMESPACE=the-namespace FLAGENETES_CONFIGMAP=the-flags

flagenetes list                        # or: list --json
flagenetes get max-workers
flagenetes set max-workers 16
flagenetes unset max-workers
```

It uses your current kubeconfig context; `--context`, `--namespace` and `--configmap`
override it. It shows what's in the ConfigMap, not environment variables or defaults,
which belong to each app.

`set` refuses a value that doesn't look like the current type, so `ture` can't replace
`true`. Pass `--type` to change the type on purpose, or to set a float that's
currently a whole number: `1` looks like an int, so `0.5` needs `--type float`.

## Permissions

Apps need `list` and `watch` on the one ConfigMap, and `patch` to set flags. See
[deploy/flags.yaml](deploy/flags.yaml). Creating a missing ConfigMap also needs
`create`, which Kubernetes can't limit by name, so it's simplest to create it up front.

## Limits

- A ConfigMap holds up to 1 MiB.
- There's no history. If GitOps manages the ConfigMap, it can revert changes made here.
- Flags aren't secret. Don't put credentials in them.

## Development

```sh
cargo test

# These use your current kubeconfig context, so point it at a test cluster.
kind create cluster --name flagenetes --wait 120s
cargo test --test cluster -- --ignored
```

## License

[MIT](LICENSE)
