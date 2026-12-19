use anyhow::{Result, bail};
use clap::{Parser, Subcommand};
use enigo::{Direction, Enigo, Key, Keyboard, Settings};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    thread,
};
use tokio::{
    fs,
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream, UdpSocket},
    sync::mpsc,
};
use uuid::Uuid;

const TCP_PORT: u16 = 7878;
const UDP_PORT: u16 = 7879;
const MAX_MESSAGE_SIZE: usize = 16 * 1024 * 1024;

#[derive(Parser)]
#[command(name = "paird", about = "Pair machines over your local network")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Start the paird daemon
    Serve,

    /// Discover machines on the network
    Discover,

    /// Connect to another machine
    Connect { address: String },

    /// Send a keyboard event
    Key {
        address: String,
        key: String,

        #[arg(default_value = "press")]
        action: String,
    },

    /// List remote files
    Ls {
        address: String,
        #[arg(default_value = ".")]
        path: String,
    },

    /// Read a remote file
    Cat { address: String, path: String },

    /// Delete a remote file
    Rm { address: String, path: String },

    /// Create a remote directory
    Mkdir { address: String, path: String },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", content = "data")]
enum Message {
    Hello {
        device_id: String,
        name: String,
    },

    Pair {
        code: String,
    },

    PairAccepted,

    KeyDown {
        key: String,
    },

    KeyUp {
        key: String,
    },

    FileList {
        path: String,
    },

    FileRead {
        path: String,
    },

    FileDelete {
        path: String,
    },

    FileMkdir {
        path: String,
    },

    Response {
        success: bool,
        message: String,
        data: Option<Vec<u8>>,
    },
}

type KeyboardTx = mpsc::UnboundedSender<Message>;

async fn send_message(stream: &mut TcpStream, message: &Message) -> Result<()> {
    let payload = serde_json::to_vec(message)?;

    if payload.len() > MAX_MESSAGE_SIZE {
        bail!("Message too large");
    }

    stream.write_u32(payload.len() as u32).await?;
    stream.write_all(&payload).await?;
    stream.flush().await?;

    Ok(())
}

async fn read_message(stream: &mut TcpStream) -> Result<Message> {
    let len = stream.read_u32().await? as usize;

    if len > MAX_MESSAGE_SIZE {
        bail!("Message too large");
    }

    let mut payload = vec![0; len];
    stream.read_exact(&mut payload).await?;

    Ok(serde_json::from_slice(&payload)?)
}

fn safe_path(path: &str) -> Result<PathBuf> {
    let path = Path::new(path);

    if path.is_absolute()
        || path.components().any(|component| {
            matches!(
                component,
                std::path::Component::ParentDir
                    | std::path::Component::RootDir
                    | std::path::Component::Prefix(_)
            )
        })
    {
        bail!("Invalid path");
    }

    Ok(PathBuf::from("./shared").join(path))
}

fn key_from_string(key: &str) -> Result<Key> {
    let key = match key.to_lowercase().as_str() {
        "enter" => Key::Return,
        "space" => Key::Space,
        "tab" => Key::Tab,
        "escape" => Key::Escape,
        "backspace" => Key::Backspace,
        "delete" => Key::Delete,
        "up" => Key::UpArrow,
        "down" => Key::DownArrow,
        "left" => Key::LeftArrow,
        "right" => Key::RightArrow,
        "shift" => Key::Shift,
        "ctrl" => Key::Control,
        "alt" => Key::Alt,
        "meta" => Key::Meta,
        value if value.chars().count() == 1 => Key::Unicode(value.chars().next().unwrap()),
        _ => bail!("Unknown key: {key}"),
    };

    Ok(key)
}

async fn handle_client(mut stream: TcpStream, keyboard: KeyboardTx) -> Result<()> {
    let hello = read_message(&mut stream).await?;

    println!("Client connected: {hello:?}");

    loop {
        let message = match read_message(&mut stream).await {
            Ok(message) => message,
            Err(_) => break,
        };

        let result: Result<Option<Vec<u8>>> = async {
            match message {
                Message::KeyDown { key } => {
                    keyboard.send(Message::KeyDown { key })?;
                    Ok(None)
                }

                Message::KeyUp { key } => {
                    keyboard.send(Message::KeyUp { key })?;
                    Ok(None)
                }

                Message::FileList { path } => {
                    let path = safe_path(&path)?;
                    let mut entries = fs::read_dir(path).await?;
                    let mut names = Vec::new();

                    while let Some(entry) = entries.next_entry().await? {
                        names.push(entry.file_name().to_string_lossy().to_string());
                    }

                    Ok(Some(serde_json::to_vec(&names)?))
                }

                Message::FileRead { path } => {
                    let path = safe_path(&path)?;
                    Ok(Some(fs::read(path).await?))
                }

                Message::FileDelete { path } => {
                    let path = safe_path(&path)?;
                    fs::remove_file(path).await?;
                    Ok(None)
                }

                Message::FileMkdir { path } => {
                    let path = safe_path(&path)?;
                    fs::create_dir_all(path).await?;
                    Ok(None)
                }

                _ => bail!("Unsupported message"),
            }
        }
        .await;

        let response = match result {
            Ok(data) => Message::Response {
                success: true,
                message: "OK".into(),
                data,
            },

            Err(error) => Message::Response {
                success: false,
                message: error.to_string(),
                data: None,
            },
        };

        send_message(&mut stream, &response).await?;
    }

    Ok(())
}

fn start_keyboard_thread() -> KeyboardTx {
    let (tx, mut rx) = mpsc::unbounded_channel::<Message>();

    thread::spawn(move || {
        let mut enigo = match Enigo::new(&Settings::default()) {
            Ok(enigo) => enigo,
            Err(error) => {
                eprintln!("Keyboard initialization failed: {error}");
                return;
            }
        };

        while let Some(message) = rx.blocking_recv() {
            let result = match message {
                Message::KeyDown { key } => key_from_string(&key).and_then(|key| {
                    enigo
                        .key(key, Direction::Press)
                        .map_err(anyhow::Error::from)
                }),

                Message::KeyUp { key } => key_from_string(&key).and_then(|key| {
                    enigo
                        .key(key, Direction::Release)
                        .map_err(anyhow::Error::from)
                }),

                _ => continue,
            };

            if let Err(error) = result {
                eprintln!("Keyboard error: {error}");
            }
        }
    });

    tx
}

async fn serve() -> Result<()> {
    let listener = TcpListener::bind(("0.0.0.0", TCP_PORT)).await?;

    tokio::spawn(async {
        if let Err(error) = discovery_server().await {
            eprintln!("Discovery error: {error}");
        }
    });

    let keyboard = start_keyboard_thread();

    fs::create_dir_all("./shared").await?;

    println!("paird listening on TCP {TCP_PORT}");
    println!("Shared directory: ./shared");

    loop {
        let (stream, address) = listener.accept().await?;

        println!("Incoming connection from {address}");

        let keyboard = keyboard.clone();

        tokio::spawn(async move {
            if let Err(error) = handle_client(stream, keyboard).await {
                eprintln!("Client error: {error}");
            }
        });
    }
}

async fn discovery_server() -> Result<()> {
    let socket = UdpSocket::bind(("0.0.0.0", UDP_PORT)).await?;
    let mut buffer = [0u8; 1024];

    loop {
        let (len, address) = socket.recv_from(&mut buffer).await?;

        if &buffer[..len] == b"PAIRD_DISCOVER" {
            socket.send_to(b"PAIRD_HERE", address).await?;
        }
    }
}

async fn discover() -> Result<()> {
    let socket = UdpSocket::bind(("0.0.0.0", 0)).await?;

    socket.set_broadcast(true)?;

    let broadcast = "192.168.1.255";

    socket
        .send_to(b"PAIRD_DISCOVER", (broadcast, UDP_PORT))
        .await?;

    println!("Searching for paird instances...");

    let mut buffer = [0u8; 1024];

    loop {
        let (len, address) = socket.recv_from(&mut buffer).await?;

        println!("{}: {}", address, String::from_utf8_lossy(&buffer[..len]));
    }
}

async fn client(address: &str, message: Message) -> Result<()> {
    let mut stream = TcpStream::connect(address).await?;

    send_message(
        &mut stream,
        &Message::Hello {
            device_id: Uuid::new_v4().to_string(),
            name: "paird-client".into(),
        },
    )
    .await?;

    send_message(&mut stream, &message).await?;

    let response = read_message(&mut stream).await?;

    match response {
        Message::Response {
            success,
            message,
            data,
        } => {
            if !success {
                bail!("{message}");
            }

            if let Some(data) = data {
                if let Ok(text) = std::str::from_utf8(&data) {
                    println!("{text}");
                } else {
                    tokio::io::stdout().write_all(&data).await?;
                }
            } else {
                println!("{message}");
            }
        }

        other => println!("{other:?}"),
    }

    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Command::Serve => serve().await?,

        Command::Discover => discover().await?,

        Command::Connect { address } => {
            client(
                &address,
                Message::Hello {
                    device_id: Uuid::new_v4().to_string(),
                    name: "paird-client".into(),
                },
            )
            .await?;
        }

        Command::Key {
            address,
            key,
            action,
        } => {
            let message = match action.as_str() {
                "down" => Message::KeyDown { key },
                "up" => Message::KeyUp { key },
                _ => Message::KeyDown { key },
            };

            client(&address, message).await?;
        }

        Command::Ls { address, path } => {
            client(&address, Message::FileList { path }).await?;
        }

        Command::Cat { address, path } => {
            client(&address, Message::FileRead { path }).await?;
        }

        Command::Rm { address, path } => {
            client(&address, Message::FileDelete { path }).await?;
        }

        Command::Mkdir { address, path } => {
            client(&address, Message::FileMkdir { path }).await?;
        }
    }

    Ok(())
}
