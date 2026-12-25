use bevy::app::ScheduleRunnerPlugin;
use bevy::core_pipeline::prepass::DepthPrepass;
use bevy::ecs::relationship::RelationshipSourceCollection;
use bevy::prelude::*;
use bevy::render::pipelined_rendering::PipelinedRenderingPlugin;
use bevy::render::view::NoIndirectDrawing;
use bevy::window::ExitCondition;
use bevy::winit::WinitPlugin;
use bevy_mod_openxr::add_xr_plugins;
use bevy_mod_openxr::exts::OxrExtensions;
use bevy_mod_openxr::features::fb_passthrough::OxrFbPassthroughPlugin;
use bevy_mod_openxr::init::OxrInitPlugin;
use bevy_mod_openxr::resources::OxrSessionConfig;
use bevy_mod_openxr::types::{AppInfo, EnvironmentBlendMode, Version};
use bevy_mod_xr::camera::XrCamera;
use sslgame::fields::Field;
use sslgame::hosts::visualizations::{
    AllHostVisualizations, Visualization, VisualizationInstance, VisualizationUsages,
};
use sslgame::hosts::{
    BallHost, BlueRobotHost, GameStateHost, GeometryHost, Host, HostConnection, YellowRobotHost,
};
use sslgame::ssl_game_plugin;

mod interaction;
mod interaction_old;
mod panels;

#[bevy_main]
pub fn main() -> AppExit {
    let mut app = App::new();

    // XR setup
    app.add_plugins(
        add_xr_plugins(
            DefaultPlugins
                .build()
                // Disabling pipelining improves input latency at the cost of some performance.
                .disable::<PipelinedRenderingPlugin>()
                // Disable WinitPlugin because presentation is handled by OpenXR and having winit just messes up frame pacing.
                .disable::<WinitPlugin>()
                // Basic main loop to replace WinitPlugin
                .add(ScheduleRunnerPlugin::default())
                // Only initialize for its message types
                .set(WindowPlugin {
                    primary_window: None,
                    exit_condition: ExitCondition::DontExit,
                    ..Default::default()
                })
                // All input is handled through OpenXR
                .disable::<PointerInputPlugin>(),
        )
        .set(OxrInitPlugin {
            app_info: AppInfo {
                name: "XrVis".into(),
                version: Version(0, 1, 0), // TODO: Parse from env!("CARGO_PKG_VERSION")
            },
            exts: {
                let mut exts = OxrExtensions::default();
                exts.ext_hand_interaction = true;
                exts.ext_hand_tracking = true;
                exts.fb_passthrough = true;
                exts
            },
            ..default()
        })
        .add(OxrFbPassthroughPlugin)
        .add(bevy_mod_xr::hand_debug_gizmos::HandGizmosPlugin),
    )
    .insert_resource(OxrSessionConfig {
        blend_mode_preference: vec![
            EnvironmentBlendMode::ALPHA_BLEND,
            EnvironmentBlendMode::OPAQUE,
        ],
        ..default()
    })
    .insert_resource(ClearColor(Color::NONE));

    // Without the WinitPlugin, we need to poll Android events manually
    #[cfg(target_os = "android")]
    app.add_systems(First, poll_android_events);

    // App setup
    app.add_plugins(ssl_game_plugin)
        .add_plugins(interaction_old::old_interaction_plugin)
        .add_plugins(interaction::interaction_plugins)
        .add_plugins(sslgame::panels::spatial_panel_plugin)
        .add_plugins(sslgame::panels::game_state::game_state_panel_plugin)
        .add_plugins(panels::floating_anchor::floating_anchor_plugin)
        .add_plugins(panels::global_settings::global_settings_plugin)
        .add_systems(Startup, setup)
        .add_systems(Update, modify_cameras)
        .add_systems(Update, (spawn_new_hosts, spawn_all_visualizations))
        .insert_resource(GlobalAmbientLight {
            color: Default::default(),
            brightness: 500.0,
            affects_lightmapped_meshes: false,
        });

    app.run()
}

#[cfg(target_os = "android")]
fn poll_android_events(
    mut app_exit: MessageWriter<AppExit>,
    _main_thread: bevy::ecs::system::NonSendMarker,
) {
    use bevy::android::android_activity::{MainEvent, PollEvent};
    use std::time::Duration;

    let Some(android_app) = bevy::android::ANDROID_APP.get() else {
        return;
    };

    loop {
        let mut received_main_event = false;
        android_app.poll_events(Some(Duration::ZERO), |event| {
            if let PollEvent::Main(main_event) = event {
                received_main_event = true;
                if matches!(main_event, MainEvent::Destroy) {
                    app_exit.write(AppExit::Success);
                }
            }
        });
        if !received_main_event {
            break;
        }
    }
}

#[derive(Component)]
struct CameraModified;

fn modify_cameras(
    mut commands: Commands,
    cameras: Query<Entity, (With<XrCamera>, Without<CameraModified>)>,
) {
    for cam in cameras {
        commands
            .entity(cam)
            // The depth prepass is required for robot cutouts
            .insert(DepthPrepass)
            // Gpu culling breaks on quest
            .insert(NoIndirectDrawing)
            // Bevy's MSAA is really inefficient on mobile
            .insert(Msaa::Off)
            .insert(CameraModified);
    }
}

fn spawn_new_hosts(
    mut commands: Commands,
    q_available_hosts: Query<(&Host, Has<HostConnection>, Entity)>,
    q_spawned_field: Option<Single<(&Field, Entity)>>,
) {
    if let Some((host, has_host_conn, host_entity)) = q_available_hosts.iter().next()
        && q_spawned_field.is_none()
    {
        // Spawn a new fields if there isn't one currently spawned
        if !has_host_conn {
            commands.entity(host_entity).insert(host.start_connection());
        }
        commands.spawn((
            Field,
            GeometryHost(host_entity),
            GameStateHost(host_entity),
            BallHost(host_entity),
            YellowRobotHost(host_entity),
            BlueRobotHost(host_entity),
            Transform::IDENTITY,
        ));
    }
}

fn spawn_all_visualizations(
    mut commands: Commands,
    q_fields: Query<(&YellowRobotHost, &BlueRobotHost, Entity), With<Field>>,
    q_hosts: Query<Option<&AllHostVisualizations>, With<HostConnection>>,
    q_new_visualizations: Query<(&Visualization, Entity), Without<VisualizationUsages>>,
) {
    for (yellow_host_ref, blue_host_ref, field_entity) in q_fields {
        for host_entity in yellow_host_ref.0.iter().chain(blue_host_ref.0.iter()) {
            let host_vis_list = q_hosts.get(host_entity).unwrap();
            for (vis, vis_entity) in q_new_visualizations
                .iter_many(host_vis_list.into_iter().flatten())
                .matched()
            {
                let name_lower = vis.name.to_ascii_lowercase();
                if !name_lower.contains("zone") && !name_lower.contains("obstacle") {
                    commands.spawn((VisualizationInstance(vis_entity), ChildOf(field_entity)));
                }
            }
        }
    }
}

fn setup(mut commands: Commands, mut gizmo_assets: ResMut<Assets<GizmoAsset>>) {
    // Origin marker
    let mut asset = GizmoAsset::new();
    asset.sphere(
        Isometry3d::IDENTITY,
        0.08,
        bevy::color::palettes::css::WHITE,
    );
    asset.line(
        Vec3::ZERO,
        Vec3::new(0.0, 0.0, -0.2),
        bevy::color::palettes::css::WHITE,
    );
    commands.spawn((
        Gizmo {
            handle: gizmo_assets.add(asset),
            ..default()
        },
        Transform::default(),
    ));
}
