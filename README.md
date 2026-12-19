# paird

**Pair two machines. Easily share your keyboard and files over your local network.**

`paird` is a small Rust daemon for connecting computers on the same network. The goal is to make working across multiple machines feel seamless.

## Features

- 🔍 Discover other machines on your local network.
- ⌨️ Send keyboard events to a paired machine.
- 📁 Browse and manage remote files.
- ⚡ Lightweight, written in Rust.

## Getting started

Clone the repository and build:

```bash
git clone https://github.com/geofmureithi/paird.git
cd paird
cargo build --release
```

Start the daemon:

```bash
./target/release/paird serve
```

## Usage

Discover machines on your network:

```bash
paird discover
```

Connect to a machine:

```bash
paird connect 192.168.1.20:7878
```

Send keyboard events:

```bash
paird key 192.168.1.20:7878 a down
paird key 192.168.1.20:7878 a up
```

Browse remote files:

```bash
paird ls 192.168.1.20:7878 .
paird cat 192.168.1.20:7878 notes.txt
paird mkdir 192.168.1.20:7878 documents
paird rm 192.168.1.20:7878 old.txt
```

## How it works

`paird` uses TCP for communication and UDP broadcast for discovering machines on the local network.

Remote file operations are currently restricted to a local `shared/` directory.

## Requirements

- Rust (stable)
- Machines on the same local network
- OS permissions for keyboard input simulation

## Status

Early development. The project is intentionally kept small while the core networking, keyboard and file-sharing capabilities take shape.

**Note:** Authentication and encrypted communication are not yet implemented. Only run `paird` on trusted networks.

## License

GPL-3
