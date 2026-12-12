//! Only the renderer, learner identity and monotonic clock are scripted. Core grants,
//! observation admission, C1 receipts, question/answer transactions and SQLite are real.
#![allow(dead_code)] // Each integration binary uses a different part of the same fixture.
use ai_tutor::{
    companion::{
        CompanionIdentity, MOTION_CONTRACT_VERSION, MotionExecutionKernel, SceneRuntime,
        SceneSnapshot, SceneTaskIntent,
    },
    store::{AnswerIdentity, AnswerSourceRef, LearningEvidenceQueryV2, QuestionIntent, Store, s},
};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const VECTORS: &str = include_str!("../../../../docs/workstreams/A_SIM_FIXTURES/s1_scenes_v1.json");
const WORLD: &str = "e13-synthetic-scene";
const MOTION_RIG: &str = "lite_motion_v1";

pub struct Room {
    pub files: tempfile::TempDir,
    pub store: Store,
    pub identity: AnswerIdentity,
    pub runtime: SceneRuntime,
    pub c1: MotionExecutionKernel,
    pub request: SceneTaskIntent,
    pub snapshot: SceneSnapshot,
    pub at: Instant,
}

pub fn reference(row: &Value) -> AnswerSourceRef {
    AnswerSourceRef {
        event_id: s(row, "event_id").to_owned(),
        event_version: row["event_version"].as_i64().unwrap(),
    }
}

impl Room {
    pub fn new(namespace: &str, layout: &str, wave: bool) -> Result<Self> {
        let files = tempfile::tempdir()?;
        let store = Store::open(files.path().join("evidence.sqlite3"), namespace)?;
        let learner = store.create_learner("E13 isolated fixture", "zh", "guided")?;
        let session = store.create_session_with_kind(s(&learner, "learner_id"), "story")?;
        Self::for_session(files, store, session, learner, layout, wave)
    }

    pub fn remount(self, layout: &str, wave: bool) -> Result<Self> {
        let session = self.store.session(&self.identity.session_id)?;
        let learner = self.store.learner(&self.identity.learner_id)?;
        Self::for_session(self.files, self.store, session, learner, layout, wave)
    }

    fn for_session(
        files: tempfile::TempDir,
        store: Store,
        session: Value,
        learner: Value,
        layout: &str,
        wave: bool,
    ) -> Result<Self> {
        let current = CompanionIdentity::from_session(&store.namespace, &session, &learner)?;
        let mut six = current.as_value();
        six["activity_id"] = session["activity_id"].clone();
        let identity = serde_json::from_value(six)?;
        let mut c1 = MotionExecutionKernel::default();
        let at = Instant::now();
        let registration=c1.register(&current,&json!({"contract_version":MOTION_CONTRACT_VERSION,"expected_identity":current.as_value(),
            "renderer_instance_id":"room-actor","rig":{"rig_id":"xiaoyu_lite","rig_version":"wave_stay_v1","named_actions":["wave"]}}),at)?;
        let fixture: Value = serde_json::from_str(VECTORS)?;
        let mut task = fixture["task"].clone();
        task["expected_identity"] = current.as_value();
        task["scope"]["activity_id"] = session["activity_id"].clone();
        task["renderer"] = registration["renderer"].clone();
        task["goal"]["wave"] = json!(wave);
        let request = SceneTaskIntent::from_wire(&task)?;
        let snapshot = if layout == "product_room" {
            SceneSnapshot::from_wire(&json!({
                "schema_version":"companion_scene_snapshot_room_v1","scene_instance_id":task["backend"]["instance_id"],
                "layout_revision":1,"observation_seq":1,"tick":0,
                "robot":{"x":-0.7,"z":0.5,"yaw_rad":0.0,"radius":0.12},
                "entities":[{"entity_id":"red-block","kind":"target","revision":1,
                    "x":0.8,"z":0.5,"half_x":0.06,"half_z":0.08}]}))?
        } else {
            SceneSnapshot::from_wire(&fixture["scenes"][layout])?
        };
        let mut runtime = SceneRuntime::default();
        runtime.bind(&request.owner, None, &mut c1, at)?;
        runtime.observe(&request.owner, snapshot.clone(), &mut c1, at)?;
        runtime.create(&request.owner, &request, &mut c1, at)?;
        Ok(Self {
            files,
            store,
            identity,
            runtime,
            c1,
            request,
            snapshot,
            at,
        })
    }

    pub fn claim(&mut self) -> Result<Value> {
        self.runtime.claim(
            &self.request.owner,
            &self.request.task_id,
            &mut self.c1,
            WORLD,
            MOTION_RIG,
            self.at,
        )
    }
    pub fn project(&mut self) -> Result<Option<Value>> {
        self.store.project_scene_demonstration(
            &mut self.runtime,
            &mut self.c1,
            &self.request.owner,
            &self.request.task_id,
            self.at,
        )
    }
    pub fn finish(&mut self, step: &str) -> Result<Value> {
        self.runtime.finish(
            &self.request.owner,
            &self.request.task_id,
            step,
            &mut self.c1,
            self.at,
        )
    }
    fn observe(&mut self) -> Result<()> {
        self.snapshot.observation_seq += 1;
        self.runtime.observe(
            &self.request.owner,
            self.snapshot.clone(),
            &mut self.c1,
            self.at,
        )?;
        Ok(())
    }
    pub fn execute_spatial(&mut self, grant: &Value) -> Result<Value> {
        let skill = &grant["step"]["skill"];
        let duration = skill["duration_ms"].as_u64().context("issued duration")?;
        match s(skill, "kind") {
            "approach_entity" => {
                self.snapshot.robot.x = skill["to"]["x"].as_f64().context("granted endpoint x")?;
                self.snapshot.robot.z = skill["to"]["z"].as_f64().context("granted endpoint z")?;
            }
            "face_entity" => {
                self.snapshot.robot.yaw_rad = skill["to_yaw_rad"].as_f64().context("granted yaw")?
            }
            other => anyhow::bail!("unexpected spatial grant {other}"),
        }
        self.at += Duration::from_millis(duration);
        self.snapshot.tick += 1;
        self.observe()?;
        self.finish(s(&grant["step"], "step_id"))
    }
    fn c1_request(&self, fields: Value) -> Value {
        let mut data = json!({"contract_version":MOTION_CONTRACT_VERSION,"expected_identity":self.request.owner.identity.as_value(),
            "renderer":self.request.owner.renderer});
        data.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        data
    }
    pub fn start_wave(&mut self, grant: &Value) -> Result<Value> {
        let step = s(&grant["step"], "step_id");
        let current = &self.request.owner;
        let pose = self.snapshot.robot;
        let observation=self.c1_request(json!({"observation_seq":1,"position":[pose.x,0,pose.z],"yaw_deg":pose.yaw_rad.to_degrees()}));
        self.c1.observe(&current.identity, &observation, self.at)?;
        self.runtime.check_c1_admission(
            &current.identity,
            &current.activity_id,
            &current.renderer,
            step,
            &mut self.c1,
            self.at,
        )?;
        let claim = self.c1_request(json!({"request_id":step}));
        let execution = self
            .c1
            .claim(&current.identity, &claim, WORLD, MOTION_RIG, self.at)?;
        let started = self.c1_request(
            json!({"execution_id":execution["execution_id"],"receipt_seq":1,"status":"started"}),
        );
        self.runtime.accept_c1_receipt(
            &current.identity,
            &current.activity_id,
            &mut self.c1,
            &started,
            self.at,
        )?;
        Ok(execution)
    }
    pub fn complete_c1(&mut self, execution: &Value, duration: u64) -> Result<()> {
        self.at += Duration::from_millis(duration);
        let completed = self.c1_request(
            json!({"execution_id":execution["execution_id"],"receipt_seq":2,"status":"completed"}),
        );
        let owner = &self.request.owner;
        self.runtime.accept_c1_receipt(
            &owner.identity,
            &owner.activity_id,
            &mut self.c1,
            &completed,
            self.at,
        )?;
        Ok(())
    }
    pub fn observe_wave_end(&mut self) -> Result<()> {
        self.observe()
    }
    pub fn complete_spatial_task(&mut self) -> Result<Value> {
        for _ in 0..64 {
            let grant = self.claim()?;
            let terminal = self.execute_spatial(&grant)?;
            if terminal["status"] == "completed" {
                return Ok(terminal);
            }
        }
        anyhow::bail!("reference scene exceeded Core's step budget")
    }
    pub fn page(&self) -> Result<Value> {
        self.store.learning_evidence_page(&LearningEvidenceQueryV2 {
            schema_version: 2,
            identity: self.identity.clone(),
            before: None,
            limit: 32,
        })
    }
    pub fn question(&self, words: &str) -> Result<AnswerSourceRef> {
        Ok(reference(&self.store.record_learning_question(
            &QuestionIntent {
                identity: self.identity.clone(),
                text: words.into(),
            },
        )?))
    }
    pub fn demo_count(&self) -> Result<i64> {
        Ok(self.store.db.query_row("SELECT COUNT(*) FROM events e JOIN education_event_meta m ON m.event_id=e.event_id WHERE m.kind='companion_demonstration' AND m.status='active'",[],|r|r.get(0))?)
    }
    pub fn learner_counts(&self) -> Result<Value> {
        let counts=self.store.one("SELECT (SELECT count(*) FROM learner_answer_records) AS answers,
            (SELECT count(*) FROM turns WHERE role='user') AS learner_turns,(SELECT count(*) FROM submission_receipts_v2) AS submissions,
            (SELECT count(*) FROM provider_runs) AS provider_runs,(SELECT count(*) FROM memories WHERE status='active') AS memories",[])?.unwrap();
        Ok(
            json!({"counts":counts,"attempts":self.store.session(&self.identity.session_id)?["state"]["attempts"],
            "ability_assessment":self.page()?["ability_assessment"]}),
        )
    }
}
