# Compila Degrain para Linux y Windows sin instalar nada en el sistema.
FROM rust:1-bookworm
RUN apt-get update && apt-get install -y --no-install-recommends \
      gcc-mingw-w64-x86-64 g++-mingw-w64-x86-64 pkg-config libxkbcommon-dev libwayland-dev libgl1-mesa-dev \
 && rm -rf /var/lib/apt/lists/* \
 && rustup target add x86_64-pc-windows-gnu
WORKDIR /src
