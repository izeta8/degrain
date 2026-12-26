#!/bin/sh
# Ejecuta un comando dentro del contenedor de compilacion, como el usuario actual.
cd "$(dirname "$0")" && mkdir -p target/cargo-home
exec sudo docker run --rm -u "$(id -u):$(id -g)" -e CARGO_HOME=/src/target/cargo-home -e HOME=/tmp \
  -v "$PWD":/src ${EXTRA_MOUNT:+-v $EXTRA_MOUNT} -w /src degrain-build "$@"
