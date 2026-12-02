use super::super::scene_contract::{X_MIN, Z_MAX, Z_MIN};
use super::*;
use std::f64::consts::FRAC_PI_2;

fn entity(id: &str, kind: EntityKind, x: f64, z: f64, half_x: f64, half_z: f64) -> SceneEntity {
    SceneEntity {
        entity_id: id.into(),
        revision: 1,
        kind,
        x,
        z,
        half_x,
        half_z,
    }
}

fn room(x: f64, z: f64, radius: f64, entities: Vec<SceneEntity>) -> SceneSnapshot {
    SceneSnapshot {
        surface: SceneSurface::Legacy,
        scene_instance_id: "room".into(),
        layout_revision: 1,
        observation_seq: 1,
        tick: 0,
        robot: SceneRobot {
            x,
            z,
            radius,
            yaw_rad: 0.0,
        },
        entities,
    }
}

fn goal() -> SceneGoal {
    SceneGoal {
        target_entity_id: "block".into(),
        max_distance: 0.28,
        yaw_tolerance_rad: 0.08,
        wave: true,
    }
}

fn direct() -> SceneSnapshot {
    room(
        -0.8,
        0.5,
        0.08,
        vec![entity("block", EntityKind::Target, 0.8, 0.5, 0.06, 0.06)],
    )
}

fn sample_after(scene: &SceneSnapshot, step: &SceneSkill) -> SceneSnapshot {
    let mut next = scene.clone();
    next.observation_seq += 1;
    next.tick += 1;
    match step.command {
        SceneCommand::ApproachEntity { to } => {
            next.robot.x = to.x;
            next.robot.z = to.z;
        }
        SceneCommand::FaceEntity { to_yaw_rad } => next.robot.yaw_rad = to_yaw_rad,
        SceneCommand::Wave => panic!("wave has no geometric endpoint"),
    }
    next
}

fn endpoint(step: &SceneSkill) -> ScenePoint {
    match step.command {
        SceneCommand::ApproachEntity { to } => to,
        _ => panic!("expected approach"),
    }
}

fn dt(step: &SceneSkill) -> Duration {
    Duration::from_millis(step.duration_ms())
}

#[test]
fn every_receding_step_clears_the_divider_and_proves_only_its_observed_endpoint() -> Result<()> {
    let mut scene = room(
        -0.85,
        0.20,
        0.08,
        vec![
            entity("block", EntityKind::Target, 0.85, 0.32, 0.06, 0.06),
            entity("divider", EntityKind::Obstacle, 0.0, 0.20, 0.075, 0.45),
            entity("gate", EntityKind::Obstacle, -1.10, 1.075, 0.075, 0.425),
        ],
    );
    let mut goal = goal();
    goal.max_distance = 0.081; // Tighter than a grid cell beyond the radius.
    goal.yaw_tolerance_rad = 0.0;
    let mut highest_z = scene.robot.z;
    let mut walked = 0.0;
    let mut turned = false;

    for _ in 0..24 {
        let initial = scene.clone();
        let step = compile_next_skill(&scene, &goal)?.unwrap();
        validate_scene_step(&step, &scene, &goal)?;
        assert_eq!(initial, scene);
        assert!(!step_effect(&step, &scene, &goal)?);
        if step.kind() == SceneSkillKind::Wave {
            assert!(turned);
            assert!(highest_z > 0.65 + scene.robot.radius);
            assert!(walked > 1.7 && walked < MAX_ROUTE_M);
            let e = scene_effects(&scene, &goal)?;
            assert!(e.arrived && e.facing);
            let surface = nearest(
                ScenePoint::robot(&scene.robot),
                scene.entity("block").unwrap(),
            );
            let clearance = surface.distance(ScenePoint::robot(&scene.robot));
            assert!(clearance > scene.robot.radius && clearance <= goal.max_distance);
            goal.wave = false;
            assert!(compile_next_skill(&scene, &goal)?.is_none());
            return Ok(());
        }
        let next = sample_after(&scene, &step);
        match step.command {
            SceneCommand::ApproachEntity { to } => {
                assert!(!turned);
                let from = ScenePoint::robot(&scene.robot);
                assert!(from.distance(to) <= MAX_APPROACH_STEP_M + ROUNDING);
                walked += from.distance(to);
                highest_z = highest_z.max(to.z);
                // Independently sample Euclidean clearance along the issued edge.
                for i in 0..=180 {
                    let p = from.toward(to, f64::from(i) / 180.0);
                    for e in &scene.entities {
                        let dx = ((p.x - e.x).abs() - e.half_x).max(0.0);
                        let dz = ((p.z - e.z).abs() - e.half_z).max(0.0);
                        assert!(dx.hypot(dz) > scene.robot.radius);
                    }
                }
            }
            SceneCommand::FaceEntity { to_yaw_rad } => {
                turned = true;
                assert!(scene_effects(&scene, &goal)?.arrived);
                assert!(
                    yaw_delta(scene.robot.yaw_rad, to_yaw_rad).abs()
                        <= MAX_TURN_STEP_RAD + ROUNDING
                );
            }
            SceneCommand::Wave => unreachable!(),
        }
        validate_observed_motion(&step, &scene, &next, dt(&step))?;
        assert!(step_effect(&step, &next, &goal)?);
        scene = next;
    }
    panic!("finite route failed to reach its observed goal");
}

#[test]
fn thin_wall_and_rounded_corner_check_the_whole_swept_disc() {
    let film = entity("film", EntityKind::Obstacle, 0.0761, 0.4, 0.00001, 0.18);
    let p = |x, z| ScenePoint { x, z };
    assert!(!touches(p(-1.0, 0.4), p(-1.0, 0.4), &film, 0.08));
    assert!(!touches(p(1.0, 0.4), p(1.0, 0.4), &film, 0.08));
    assert!(touches(p(-1.0, 0.4), p(1.0, 0.4), &film, 0.08));

    let square = entity("square", EntityKind::Obstacle, 0.0, 0.4, 0.2, 0.2);
    let a = p(-0.325, 0.61);
    let b = p(-0.21, 0.725);
    assert!(!touches(a, a, &square, 0.1));
    assert!(!touches(b, b, &square, 0.1));
    assert!(touches(a, b, &square, 0.1));
    assert!(!touches(p(-0.33, 0.62), p(-0.22, 0.73), &square, 0.1));
    let side = p(square.x - square.half_x - 0.1, square.z);
    assert!(touches(side, side, &square, 0.1));
    let room_edge = p(X_MIN + 0.1, Z_MIN + 0.1);
    assert!(inside(room_edge, 0.1, SceneSurface::Legacy));
    assert!(!inside(
        p(room_edge.x - f64::EPSILON, room_edge.z),
        0.1,
        SceneSurface::Legacy
    ));
}

#[test]
fn bounded_grid_and_unattainable_surface_tolerance_fail_deterministically() -> Result<()> {
    for radius in [f64::MIN_POSITIVE, 0.04, 0.08, 0.20, (Z_MAX - Z_MIN) / 2.0] {
        let grid = Grid::new(radius, SceneSurface::Legacy);
        assert!(grid.rows * grid.columns <= MAX_GRID_CELLS);
    }
    let mut scene = direct();
    scene.entities.push(entity(
        "divider",
        EntityKind::Obstacle,
        0.0,
        0.45,
        0.08,
        0.24,
    ));
    let mut g = goal();
    let first = compile_next_skill(&scene, &g)?.unwrap();
    scene.entities.reverse();
    let permuted = compile_next_skill(&scene, &g)?.unwrap();
    assert_eq!(first.command(), permuted.command());
    assert_eq!(first.dependency_digest(), permuted.dependency_digest());
    for distance in [0.0, scene.robot.radius] {
        g.max_distance = distance;
        assert_eq!(
            compile_next_skill(&scene, &g).unwrap_err().to_string(),
            "scene_path_blocked"
        );
    }

    // The largest legal disc leaves exactly one z row. A diagonal approach would
    // leave the room; the horizontal segment still reaches the target distance band.
    let mut one_row = room(
        -0.35,
        0.625,
        0.875,
        vec![entity("block", EntityKind::Target, 1.20, 0.5, 0.03, 0.03)],
    );
    g.max_distance = 1.0;
    for _ in 0..3 {
        if scene_effects(&one_row, &g)?.arrived {
            break;
        }
        let step = compile_next_skill(&one_row, &g)?.unwrap();
        let to = endpoint(&step);
        assert_eq!(to.z, one_row.robot.z);
        let next = sample_after(&one_row, &step);
        validate_observed_motion(&step, &one_row, &next, dt(&step))?;
        one_row = next;
    }
    assert!(scene_effects(&one_row, &g)?.arrived);
    Ok(())
}

#[test]
fn footprint_and_visibility_distinguish_narrow_gap_nearby_but_sealed_and_clear() -> Result<()> {
    let mut narrow = room(
        -0.6,
        0.5,
        0.08,
        vec![
            entity("low", EntityKind::Obstacle, 0.0, 0.09, 0.03, 0.34),
            entity("high", EntityKind::Obstacle, 0.0, 1.035, 0.03, 0.465),
            entity("block", EntityKind::Target, 0.75, 0.5, 0.04, 0.04),
        ],
    );
    let g = goal();
    assert_eq!(
        compile_next_skill(&narrow, &g).unwrap_err().to_string(),
        "scene_path_blocked"
    );
    narrow.robot.radius = 0.06;
    assert_eq!(
        compile_next_skill(&narrow, &g)?.unwrap().kind(),
        SceneSkillKind::ApproachEntity
    );

    let mut sealed = room(
        -0.11,
        0.6,
        0.04,
        vec![
            entity("block", EntityKind::Target, 0.11, 0.6, 0.035, 0.035),
            entity("wall", EntityKind::Obstacle, 0.0, 0.625, 0.005, 0.875),
        ],
    );
    sealed.robot.yaw_rad = FRAC_PI_2;
    let effects = scene_effects(&sealed, &g)?;
    assert!(!effects.arrived && !effects.facing);
    assert_eq!(
        compile_next_skill(&sealed, &g).unwrap_err().to_string(),
        "scene_path_blocked"
    );
    sealed.entities.pop();
    let effects = scene_effects(&sealed, &g)?;
    assert!(effects.arrived && effects.facing);
    assert_eq!(
        compile_next_skill(&sealed, &g)?.unwrap().kind(),
        SceneSkillKind::Wave
    );
    Ok(())
}

#[test]
fn target_motion_recompiles_a_new_waypoint_and_dependencies_ignore_decor_and_self() -> Result<()> {
    let g = goal();
    let scene = direct();
    let original = compile_next_skill(&scene, &g)?.unwrap();
    let mut moved = scene.clone();
    moved.entities[0].z = 1.18;
    moved.entities[0].revision += 1;
    moved.layout_revision += 1;
    assert_eq!(
        validate_scene_step(&original, &moved, &g)
            .unwrap_err()
            .to_string(),
        "scene_step_dependencies"
    );
    let replan = compile_next_skill(&moved, &g)?.unwrap();
    assert_ne!(endpoint(&original), endpoint(&replan));

    moved.entities[0].z = scene.entities[0].z;
    assert_ne!(
        semantic_dependencies(&moved, &g)?,
        original.dependency_digest()
    );
    let mut independent = scene.clone();
    independent
        .entities
        .push(entity("poster", EntityKind::Decoration, 0.0, 0.5, 0.2, 0.2));
    independent.entities.reverse();
    independent.layout_revision += 1;
    independent.observation_seq += 1;
    validate_scene_step(&original, &independent, &g)?;
    independent.robot.x += 0.001;
    independent.tick += 1;
    assert_eq!(
        semantic_dependencies(&independent, &g)?,
        original.dependency_digest()
    );
    assert_eq!(
        validate_scene_step(&original, &independent, &g)
            .unwrap_err()
            .to_string(),
        "scene_step_start"
    );
    independent.scene_instance_id = "other".into();
    assert_eq!(
        validate_scene_step(&original, &independent, &g)
            .unwrap_err()
            .to_string(),
        "scene_step_dependencies"
    );
    moved.entities[0].entity_id = "replacement".into();
    assert_eq!(
        compile_next_skill(&moved, &g).unwrap_err().to_string(),
        "scene_target_missing"
    );
    Ok(())
}

#[test]
fn observation_evidence_enforces_the_issued_axis_direction_clock_speed_and_tick() -> Result<()> {
    let g = goal();
    let scene = direct();
    let step = compile_next_skill(&scene, &g)?.unwrap();
    let end = sample_after(&scene, &step);
    let error = |old: &SceneSnapshot, new: &SceneSnapshot, dt: Duration| {
        validate_observed_motion(&step, old, new, dt)
            .unwrap_err()
            .to_string()
    };
    validate_observed_motion(&step, &scene, &end, dt(&step))?;
    assert_eq!(error(&scene, &end, Duration::ZERO), "scene_step_progress");
    assert_eq!(
        error(&scene, &end, Duration::from_millis(1)),
        "scene_step_speed"
    );
    let mut invalid = end.clone();
    invalid.robot.z += 0.001;
    assert_eq!(error(&scene, &invalid, dt(&step)), "scene_step_path");
    invalid = end.clone();
    invalid.robot.yaw_rad += 0.001;
    assert_eq!(error(&scene, &invalid, dt(&step)), "scene_step_path");
    invalid = end.clone();
    invalid.tick = scene.tick;
    assert_eq!(error(&scene, &invalid, dt(&step)), "scene_step_progress");

    let mut half = end.clone();
    half.robot.x = (scene.robot.x + end.robot.x) * 0.5;
    validate_observed_motion(&step, &scene, &half, dt(&step))?;
    assert!(!step_effect(&step, &half, &g)?);
    let mut reversed = half.clone();
    reversed.robot.x = scene.robot.x;
    reversed.observation_seq += 1;
    reversed.tick += 1;
    assert_eq!(error(&half, &reversed, dt(&step)), "scene_step_path");
    let mut stationary = scene.clone();
    stationary.observation_seq += 1;
    validate_observed_motion(&step, &scene, &stationary, Duration::ZERO)?;
    Ok(())
}

#[test]
fn turning_across_pi_uses_the_shortest_arc_and_wave_requires_separate_c1_evidence() -> Result<()> {
    let mut scene = room(
        0.0,
        0.45,
        0.08,
        vec![entity("block", EntityKind::Target, -0.003, 0.2, 0.04, 0.04)],
    );
    let mut g = goal();
    g.yaw_tolerance_rad = 0.0;
    scene.robot.yaw_rad = PI - 0.04;
    let turn = compile_next_skill(&scene, &g)?.unwrap();
    assert_eq!(turn.kind(), SceneSkillKind::FaceEntity);
    let end = sample_after(&scene, &turn);
    assert!(end.robot.yaw_rad < -3.0 && turn.duration_ms() < 25);
    validate_observed_motion(&turn, &scene, &end, dt(&turn))?;
    assert!(step_effect(&turn, &end, &g)?);
    let mut moved = end.clone();
    moved.robot.x += 0.001;
    assert_eq!(
        validate_observed_motion(&turn, &scene, &moved, dt(&turn))
            .unwrap_err()
            .to_string(),
        "scene_step_path"
    );
    assert_eq!(
        validate_observed_motion(&turn, &scene, &end, Duration::from_millis(1))
            .unwrap_err()
            .to_string(),
        "scene_step_speed"
    );

    let wave = compile_next_skill(&end, &g)?.unwrap();
    assert_eq!(wave.kind(), SceneSkillKind::Wave);
    let mut still = end.clone();
    still.observation_seq += 1;
    validate_observed_motion(&wave, &end, &still, dt(&wave))?;
    assert!(!step_effect(&wave, &still, &g)?);
    still.tick += 1; // Identical endpoints may hide a leave-and-return on the fixed root.
    assert_eq!(
        validate_observed_motion(&wave, &end, &still, dt(&wave))
            .unwrap_err()
            .to_string(),
        "scene_step_progress"
    );
    Ok(())
}

#[test]
fn zero_yaw_tolerance_handles_both_pi_encodings_and_requires_observed_turn_progress() -> Result<()>
{
    let mut scene = room(
        0.0,
        0.45,
        0.08,
        vec![entity("block", EntityKind::Target, 0.0, 0.2, 0.04, 0.04)],
    );
    let mut g = goal();
    g.yaw_tolerance_rad = 0.0;
    g.wave = false;
    scene.robot.yaw_rad = -PI;
    assert!(scene_effects(&scene, &g)?.facing);
    assert!(compile_next_skill(&scene, &g)?.is_none());

    // This legal pose is exactly one representable angle away from -π.
    scene.robot.yaw_rad = f64::from_bits((-PI).to_bits() - 1);
    assert!(!scene_effects(&scene, &g)?.facing);
    let step = compile_next_skill(&scene, &g)?.unwrap();
    assert_eq!(step.kind(), SceneSkillKind::FaceEntity);
    let mut still = scene.clone();
    still.observation_seq += 1;
    still.tick += 1;
    assert!(!step_effect(&step, &still, &g)?);

    let mut reached = still;
    reached.robot.yaw_rad = -PI; // The target angle is reported using the other valid encoding.
    validate_observed_motion(&step, &scene, &reached, dt(&step))?;
    assert!(step_effect(&step, &reached, &g)?);
    assert!(scene_effects(&reached, &g)?.facing);
    assert!(compile_next_skill(&reached, &g)?.is_none());
    Ok(())
}

#[test]
fn product_rug_supports_the_measured_character_and_the_actual_red_block() -> Result<()> {
    let radius = 1.0135693293413723;
    let mut scene = room(
        -1.18,
        1.0,
        radius,
        vec![entity("block", EntityKind::Target, 1.20, 1.16, 0.08, 0.08)],
    );
    assert!(scene.validate().is_err());
    scene.surface = SceneSurface::ProductRug;
    let mut target = goal();
    target.wave = false;
    target.max_distance = radius + 0.12;
    scene.validate()?;
    assert_eq!(SceneSnapshot::from_wire(&scene.as_value())?, scene);
    let mut steps = 0;
    while let Some(step) = compile_next_skill(&scene, &target)? {
        let next = sample_after(&scene, &step);
        validate_observed_motion(&step, &scene, &next, dt(&step))?;
        scene = next;
        steps += 1;
        assert!(steps < 16);
    }
    assert!(steps >= 3);
    assert!(scene_effects(&scene, &target)?.facing);
    scene.robot.z = 0.263;
    assert!(scene.validate().is_err());
    Ok(())
}

#[test]
fn an_edit_can_carry_a_final_in_bounds_displacement_but_cannot_finish_the_old_step() -> Result<()> {
    let scene = direct();
    let goal = goal();
    let old = compile_next_skill(&scene, &goal)?.unwrap();
    let mut after = sample_after(&scene, &old);
    after.entities[0].revision += 1;
    after.entities[0].z += 0.2;
    after.layout_revision += 1;
    validate_stopping_motion(&old, &scene, &after, dt(&old))?;
    assert_eq!(
        step_effect(&old, &after, &goal).unwrap_err().to_string(),
        "scene_step_dependencies"
    );
    let next = compile_next_skill(&after, &goal)?.unwrap();
    assert_eq!(old.target_binding(), ("block", 1));
    assert_eq!(next.target_binding(), ("block", 2));

    // A changed scene cannot advance the trusted root off the authorized segment.
    let mut teleported = after.clone();
    teleported.robot.z += 0.1;
    assert_eq!(
        validate_stopping_motion(&old, &scene, &teleported, dt(&old))
            .unwrap_err()
            .to_string(),
        "scene_step_path"
    );
    assert_eq!(
        validate_stopping_motion(&old, &scene, &after, Duration::from_millis(1))
            .unwrap_err()
            .to_string(),
        "scene_step_speed"
    );

    // Deletion retains the measured displacement but removes the ability to select any next step.
    let mut deleted = after.clone();
    deleted.entities.clear();
    validate_stopping_motion(&old, &scene, &deleted, dt(&old))?;
    assert_eq!(
        compile_next_skill(&deleted, &goal).unwrap_err().to_string(),
        "scene_target_missing"
    );

    // The robot's new pose may be valid while the swept path crosses a newly moved thin wall.
    after.entities.push(entity(
        "slider",
        EntityKind::Obstacle,
        (scene.robot.x + after.robot.x) * 0.5,
        scene.robot.z,
        0.004,
        0.10,
    ));
    after.validate()?;
    assert_eq!(
        validate_stopping_motion(&old, &scene, &after, dt(&old))
            .unwrap_err()
            .to_string(),
        "scene_step_path"
    );
    Ok(())
}

#[test]
fn stopping_between_edits_preserves_the_immediately_preceding_obstacle_layout() -> Result<()> {
    let original = direct();
    let step = compile_next_skill(&original, &goal())?.unwrap();
    let mut last = original.clone();
    let mut latest = sample_after(&original, &step);
    let wall_x = (last.robot.x + latest.robot.x) * 0.5;
    last.entities.push(entity(
        "transient",
        EntityKind::Obstacle,
        wall_x,
        last.robot.z,
        0.005,
        0.15,
    ));
    last.layout_revision += 1;
    last.validate()?;
    latest.layout_revision = last.layout_revision + 1;
    latest.validate()?;
    validate_stopping_motion(&step, &original, &latest, dt(&step))?;
    assert_eq!(
        validate_previous_stop_layout(&last, &latest)
            .unwrap_err()
            .to_string(),
        "scene_step_path"
    );
    Ok(())
}
