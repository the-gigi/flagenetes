# Run the example

[watch.rs](watch.rs) prints 4 flags every second. Here you run it twice against the
same ConfigMap, once in a pod and once on your machine, and then change a flag and
see both pick it up.

You need Docker, [kind](https://kind.sigs.k8s.io), kubectl and Rust. Run everything
from the root of the repo.

## Create a cluster

```sh
kind create cluster --name flagenetes --wait 120s
```

This also makes `kind-flagenetes` your current kubeconfig context.

## Run it inside the cluster

Build the image, load it into kind and start the pod:

```sh
docker build -t flagenetes-watch:local -f examples/Dockerfile .
kind load docker-image flagenetes-watch:local --name flagenetes
kubectl apply -f examples/watch.yaml --context kind-flagenetes
kubectl wait --for=condition=Ready pod/watch --timeout=60s -n default --context kind-flagenetes
```

[watch.yaml](watch.yaml) has the ConfigMap, the pod, and a service account that can
only read that ConfigMap. Follow the pod's logs:

```sh
kubectl logs -f watch -n default --context kind-flagenetes
```

```text
new-scheduler = false from the ConfigMap
max-workers = 8 from the ConfigMap
sample-rate = 0.25 from the environment
log-level = "debug" from the ConfigMap
```

## Run it outside the cluster

In a second terminal, run the same code on your machine. It uses your current
kubeconfig context, so check that first:

```sh
kubectl config current-context   # kind-flagenetes
cargo run --example watch
```

The output is the same except for `sample-rate`. `SAMPLE_RATE` is only set in the pod,
so here you get the default:

```text
sample-rate = 0.1 from the default
```

## Change a flag

The flags are just keys in a ConfigMap, so plain kubectl can change them. In a third
terminal:

```sh
kubectl patch configmap the-flags \
  --type merge \
  -p '{"data":{"new-scheduler":"true"}}' \
  -n default --context kind-flagenetes
```

ConfigMap values are always strings, hence the quotes around `"true"`. Both copies
should switch to this almost at once, with no restart:

```text
new-scheduler = true from the ConfigMap
```

The `flagenetes` command makes the same kind of change, and also catches values of the
wrong type. Use it to set `sample-rate`:

```sh
cargo run -- set sample-rate 0.5 -n default -c the-flags --context kind-flagenetes
```

The ConfigMap wins over the environment and the default, so both copies now show 0.5.
Both changes are in the ConfigMap:

```sh
kubectl get configmap the-flags -o yaml -n default --context kind-flagenetes
```

## Clean up

```sh
kind delete cluster --name flagenetes
```
