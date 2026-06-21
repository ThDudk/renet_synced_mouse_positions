use std::collections::HashMap;
use std::net::UdpSocket;
use std::ptr::hash;
use std::time::SystemTime;
use bevy::color::palettes::css::RED;
use bevy::prelude::*;
use bevy_renet::netcode::{ClientAuthentication, ConnectToken, NetcodeClientPlugin, NetcodeClientTransport, NetcodeErrorEvent, NetcodeServerPlugin, NetcodeServerTransport, ServerAuthentication, ServerConfig};
use bevy_renet::{client_connected, RenetClient, RenetClientPlugin, RenetServer, RenetServerEvent, RenetServerPlugin};
use bevy_renet::renet::{ClientId, ConnectionConfig, DefaultChannel, ServerEvent};
use serde::{Deserialize, Serialize};

const PROTOCOL_ID: u64 = 1; // ID of the current game version — Prevents incompatible versions from communicating

#[derive(Debug, Component)]
struct Player {
    id: ClientId,
}

#[derive(Debug, Resource, Deref, DerefMut, Default)]
struct MousePosition(Vec2);

#[derive(Debug, Default, Resource)]
struct Lobby {
    players: HashMap<ClientId, Entity>,
}

#[derive(Debug, Serialize, Deserialize, Component)]
enum ServerMessages {
    PlayerConnected { id: ClientId },
    PlayerDisconnected { id: ClientId },
}

fn new_renet_server() -> (RenetServer, NetcodeServerTransport) {
    let server_addr = "127.0.0.1:5000".parse().unwrap(); // 127.0.0.1:500 is the localhost address
    let socket = UdpSocket::bind(server_addr).expect("Couldn't bind to address.");
    let current_time = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap(); // TODO idk why it's taking duration since EPOCH
    let server_config = ServerConfig {
        current_time, // for some reason, the current time is stored as a duration since EPOCH /shrug
        max_clients: 4,
        protocol_id: PROTOCOL_ID,
        public_addresses: vec![server_addr], // normally this would be to hide stuff, but I don't really care.
        authentication: ServerAuthentication::Unsecure, // TODO when do I switch this and to what?
    };

    let transport = NetcodeServerTransport::new(server_config, socket).unwrap();
    let server = RenetServer::new(ConnectionConfig::default()); // The server API

    (server, transport)
}

fn new_renet_client() -> (RenetClient, NetcodeClientTransport) {
    let server_addr = "127.0.0.1:5000".parse().unwrap();
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap(); // also uses localhost, but this represents the client address
    let current_time = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap();
    let client_id = current_time.as_millis() as u64;
    let authentication = ClientAuthentication::Unsecure { // TODO when do I switch from Unsecure, and to what. I think the steam matchmaking system will allow me to send a ConnectToken from the server validating the client
        client_id,
        protocol_id: PROTOCOL_ID,
        server_addr,
        user_data: None,
    };

    let transport = NetcodeClientTransport::new(current_time, authentication, socket).unwrap();
    let client = RenetClient::new(ConnectionConfig::default()); // The client API

    (client, transport)
}

fn main() {
    // read console arguments for if you're host or client
    let args: Vec<String> = std::env::args().collect();

    let is_host = match args[1].as_str() {
        "client" => false,
        "server" => true,
        _ => panic!("Invalid argument, must be \"client\" or \"server\"."),
    };


    let mut app = App::new();

    app.add_plugins(DefaultPlugins);
    app.insert_resource(Lobby::default());

    if is_host {
        app.add_plugins((
            RenetServerPlugin,
            NetcodeServerPlugin,
        ));
        let (server, transport) = new_renet_server();
        app.insert_resource(server);
        app.insert_resource(transport);
        app.add_systems(
            Update,
            (server_update_system, server_sync_players).run_if(resource_exists::<RenetServer>),
        );
    } else {
        app.add_plugins((
            RenetClientPlugin,
            NetcodeClientPlugin,
        ));
        app.init_resource::<MousePosition>();
        let (client, transport) = new_renet_client();
        app.insert_resource(client);
        app.insert_resource(transport);

        app.add_systems(
            Update, (
                track_cursor_position,
                client_send_mouse_position,
                client_sync_connections_and_disconnections,
                client_sync_positions
            ).run_if(client_connected),
        );
    }

    app.add_systems(Startup, setup);
    app.add_observer(update_players_on_join);
    app.add_observer(|error: On<NetcodeErrorEvent>| panic!("{}", *error));

    app.run();
}

fn update_players_on_join(
    server_event: On<RenetServerEvent>,
    mut commands: Commands,
    mut lobby: ResMut<Lobby>,
    mut server: ResMut<RenetServer>,
) {
    match **server_event {
        ServerEvent::ClientConnected { client_id } => {
            println!("Player {} connected.", client_id);
            let player_entity = commands
                .spawn((
                    Sprite::from_color(RED, Vec2::splat(30.)),
                    Transform::from_xyz(0.0, 0.5, 0.0),
                ))
                .insert(Player { id: client_id })
                .id();

            // tell the new players that all existing player "connected"
            for &player_id in lobby.players.keys() {
                let message = bincode::serialize(&ServerMessages::PlayerConnected { id: player_id }).unwrap();
                server.send_message(client_id, DefaultChannel::ReliableOrdered, message);
            }

            // update all other players about the new player (including the new player)
            lobby.players.insert(client_id, player_entity);

            let message = bincode::serialize(&ServerMessages::PlayerConnected { id: client_id }).unwrap();
            server.broadcast_message(DefaultChannel::ReliableOrdered, message);
        }
        ServerEvent::ClientDisconnected { client_id, reason } => {
            println!("Player {} disconnected: {}", client_id, reason);
            if let Some(player_entity) = lobby.players.remove(&client_id) {
                commands.entity(player_entity).despawn();
            }

            let message = bincode::serialize(&ServerMessages::PlayerDisconnected { id: client_id }).unwrap();
            server.broadcast_message(DefaultChannel::ReliableOrdered, message);
        }
    }
}

fn setup(mut commands: Commands) {
    commands.spawn(Camera2d);
}

/// Updates all client positions
fn server_update_system(mut commands: Commands, lobby: Res<Lobby>, mut server: ResMut<RenetServer>) {
    for client_id in server.clients_id() {
        while let Some(message) = server.receive_message(client_id, DefaultChannel::Unreliable) {
            let position: Vec2 = bincode::deserialize(&message).unwrap(); // TODO what is bincode

            if let Some(player_entity) = lobby.players.get(&client_id) {
                commands.entity(*player_entity)
                    .insert(Transform::from_xyz(position.x, position.y, 0.));
            }
        }
    }
}

fn server_sync_players(mut server: ResMut<RenetServer>, query: Query<(&Transform, &Player)>) {
    let mut players: HashMap<ClientId, Vec2> = HashMap::new();
    for (transform, player) in query.iter() {
        players.insert(player.id, transform.translation.truncate());
    }

    let sync_message = bincode::serialize(&players).unwrap();
    server.broadcast_message(DefaultChannel::Unreliable, sync_message);
}

fn track_cursor_position(
    mut mouse_position: ResMut<MousePosition>,
    windows: Query<&Window>,
    camera_q: Query<(&Camera, &GlobalTransform)>,
) {
    let window = windows.single().expect("There should be a window.");
    let (camera, camera_transform) = camera_q.single().expect("There should only be 1 camera.");

    if let Some(world_position) = window
        .cursor_position()
        .and_then(|cursor| camera.viewport_to_world_2d(camera_transform, cursor).ok())
    {
        mouse_position.0 = world_position;
    }
}

fn client_send_mouse_position(
    mouse_position: Res<MousePosition>,
    mut client: ResMut<RenetClient>,
) {
    let mouse_pos_bytes = bincode::serialize(&mouse_position.0).unwrap();
    client.send_message(DefaultChannel::Unreliable, mouse_pos_bytes);
}
fn client_sync_connections_and_disconnections(
    mut commands: Commands,
    mut client: ResMut<RenetClient>,
    mut lobby: ResMut<Lobby>,
) {
    while let Some(message) = client.receive_message(DefaultChannel::ReliableOrdered) {
        let message: ServerMessages = bincode::deserialize(&message).unwrap();
        match message {
            ServerMessages::PlayerConnected { id } => {
                println!("Player {} connected.", id);
                let player_entity = commands
                    .spawn((
                        Sprite::from_color(RED, Vec2::splat(30.)),
                        Transform::from_xyz(0.0, 0.5, 0.0),
                    ))
                    .id();

                lobby.players.insert(id, player_entity); // register with lobby
            }
            ServerMessages::PlayerDisconnected { id } => {
                println!("Player {} disconnected.", id);
                lobby.players.get(&id).map(|entity| {
                    commands.entity(*entity).despawn();
                });
            }
        }
    }

}

fn client_sync_positions(mut commands: Commands, mut client: ResMut<RenetClient>, lobby: Res<Lobby>) {
    while let Some(message) = client.receive_message(DefaultChannel::Unreliable) {
        let players: HashMap<ClientId, Vec2> = bincode::deserialize(&message).unwrap();

        players.into_iter()
            .filter(|(client_id, _pos)| lobby.players.contains_key(client_id))
            .map(|(client_id, pos)| (lobby.players[&client_id], pos))
            .for_each(|(client_entity, position)| {
                commands.entity(client_entity).insert(Transform::from_xyz(position.x, position.y, 0.));
            });
    }
}