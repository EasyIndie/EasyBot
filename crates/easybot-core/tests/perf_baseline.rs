//! 消息管线 / 规则引擎性能基线（E11 / B1）
//!
//! 7 项场景（冻结方案 §9 性能验收口径）：
//! 1. 无规则时额外开销
//! 2. 单规则包执行开销
//! 3. 多规则包执行开销
//! 4. Guard 超时（有界等待）
//! 5. Observe 队列积压（命中日志写入）
//! 6. 热加载期间消息处理
//! 7. 多 Adapter 并发消息
//!
//! 断言使用宽松上界（防 CI 抖动误报），同时打印各项耗时供基准对比。

use std::sync::Arc;
use std::time::{Duration, Instant};

use easybot_core::bus::EventBus;
use easybot_core::pipeline::MessagePipeline;
use easybot_core::rules::RulesEngine;
use easybot_core::types::event::{GatewayEvent, event_types};

fn tmp_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "eb-perf-{tag}-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_pack(dir: &std::path::Path, pack: &str, yaml: &str) {
    let p = dir.join(pack).join("rules");
    std::fs::create_dir_all(&p).unwrap();
    std::fs::write(p.join(format!("{pack}.yaml")), yaml).unwrap();
}

fn event(i: usize) -> GatewayEvent {
    GatewayEvent::new(
        event_types::MESSAGE_INBOUND,
        "perf",
        serde_json::json!({
            "id": format!("m{i}"),
            "platform": "perf",
            "bot_id": "perf",
            "msg_type": "text",
            "text": "hello vip message",
            "sender": {"id": "u1"},
            "chat_id": "c1",
            "chat_type": "group",
            "timestamp": 0,
        }),
    )
}

const TRANSFORM_PACK: &str = r#"
name: transform-pack
version: 1.0.0
rulesSchemaVersion: 1
mode: transform
rules:
  - id: tag-vip
    on: inbound
    priority: 1
    when:
      textContainsAny: ["vip"]
    actions:
      - type: tag
        name: vip
"#;

#[tokio::test]
async fn perf_baseline_7_scenarios() {
    const N: usize = 2000;

    // 1) 无规则额外开销
    let bus = Arc::new(EventBus::new());
    let pipeline = Arc::new(MessagePipeline::new());
    bus.set_pipeline(pipeline.clone());
    let mut rx = bus.subscribe(event_types::MESSAGE_INBOUND);
    let start = Instant::now();
    for i in 0..N {
        bus.publish_inbound(event(i)).await;
    }
    let no_rules = start.elapsed();
    drain(&mut rx);
    println!("[perf] 1) no rules: {N} msgs in {no_rules:?}");
    assert!(
        no_rules < Duration::from_secs(5),
        "no-rules too slow: {no_rules:?}"
    );

    // 2) 单规则包
    let dir = tmp_dir("single");
    write_pack(&dir, "transform-pack", TRANSFORM_PACK);
    let engine = Arc::new(RulesEngine::new(&dir));
    bus2_setup(&pipeline, &engine);
    assert_eq!(engine.load_now().packs.len(), 1);
    let mut rx = bus.subscribe(event_types::MESSAGE_INBOUND);
    let start = Instant::now();
    for i in 0..N {
        bus.publish_inbound(event(i)).await;
    }
    let single = start.elapsed();
    drain(&mut rx);
    println!("[perf] 2) single pack: {N} msgs in {single:?}");
    assert!(
        single < Duration::from_secs(10),
        "single-pack too slow: {single:?}"
    );

    // 3) 多规则包（5 个）
    for i in 0..4 {
        write_pack(
            &dir,
            &format!("pack-{i}"),
            &TRANSFORM_PACK.replace("transform-pack", &format!("pack-{i}")),
        );
    }
    assert_eq!(engine.load_now().packs.len(), 5);
    let mut rx = bus.subscribe(event_types::MESSAGE_INBOUND);
    let start = Instant::now();
    for i in 0..N {
        bus.publish_inbound(event(i)).await;
    }
    let multi = start.elapsed();
    drain(&mut rx);
    println!("[perf] 3) 5 packs: {N} msgs in {multi:?}");
    assert!(
        multi < Duration::from_secs(15),
        "multi-pack too slow: {multi:?}"
    );

    // 4) Guard 超时（有界等待）：慢 guard（1ms 超时，fail-open）
    let slow_dir = tmp_dir("guard-timeout");
    write_pack(
        &slow_dir,
        "slow-guard",
        r#"
name: slow-guard
version: 1.0.0
rulesSchemaVersion: 1
mode: guard
budgetMs: 5
rules:
  - id: slow
    on: inbound
    actions:
      - type: block
        reason: x
"#,
    );
    // 用自定义 hook 模拟慢守卫（1ms 超时）
    struct Slow;
    #[async_trait::async_trait]
    impl easybot_core::pipeline::MessageHook for Slow {
        fn name(&self) -> &str {
            "slow"
        }
        fn timeout(&self) -> Duration {
            Duration::from_millis(1)
        }
        async fn guard(
            &self,
            _msg: &mut easybot_core::pipeline::FlowMessage,
        ) -> easybot_core::pipeline::HookDecision {
            tokio::time::sleep(Duration::from_millis(50)).await;
            easybot_core::pipeline::HookDecision::Allow
        }
    }
    let bus4 = EventBus::new();
    let p4 = Arc::new(MessagePipeline::new());
    p4.set_hooks(vec![Arc::new(Slow)], vec![]);
    bus4.set_pipeline(p4.clone());
    let mut rx4 = bus4.subscribe(event_types::MESSAGE_INBOUND);
    let start = Instant::now();
    for i in 0..50 {
        bus4.publish_inbound(event(i)).await;
    }
    let timeout_cost = start.elapsed();
    println!("[perf] 4) guard timeout: 50 msgs in {timeout_cost:?} (bounded wait)");
    assert!(
        timeout_cost < Duration::from_secs(5),
        "guard timeout not bounded: {timeout_cost:?}"
    );
    drain(&mut rx4);
    let _ = std::fs::remove_dir_all(&slow_dir);

    // 5) Observe 队列积压（命中日志写入 5000 条，环形缓冲有界）
    let obs_dir = tmp_dir("observe");
    write_pack(
        &obs_dir,
        "audit",
        r#"
name: audit
version: 1.0.0
rulesSchemaVersion: 1
mode: observe
rules:
  - id: log-all
    on: inbound
    actions:
      - type: log
        message: "saw {text}"
"#,
    );
    let eng5 = Arc::new(RulesEngine::new(&obs_dir));
    eng5.load_now();
    let start = Instant::now();
    for _ in 0..5000 {
        eng5.run_observe(&event(0));
    }
    let obs_cost = start.elapsed();
    println!("[perf] 5) observe backlog: 5000 hits in {obs_cost:?} (ring cap 500)");
    assert!(eng5.hits().recent(1000).len() <= 500);
    assert!(
        obs_cost < Duration::from_secs(5),
        "observe too slow: {obs_cost:?}"
    );
    let _ = std::fs::remove_dir_all(&obs_dir);

    // 6) 热加载期间消息处理
    let start = Instant::now();
    for i in 0..20 {
        let _ = engine.load_now();
        bus.publish_inbound(event(i)).await;
    }
    let reload_cost = start.elapsed();
    println!("[perf] 6) hot reload x20 + 20 msgs in {reload_cost:?}");
    assert!(
        reload_cost < Duration::from_secs(15),
        "reload too slow: {reload_cost:?}"
    );
    drain(&mut rx);

    // 7) 多 Adapter 并发消息（8 任务 × 200）
    let start = Instant::now();
    let mut handles = Vec::new();
    for _ in 0..8 {
        let bus = bus.clone();
        handles.push(tokio::spawn(async move {
            for i in 0..200 {
                bus.publish_inbound(event(i)).await;
            }
        }));
    }
    for h in handles {
        h.await.unwrap();
    }
    let concurrent = start.elapsed();
    println!("[perf] 7) concurrent 8x200 msgs in {concurrent:?}");
    assert!(
        concurrent < Duration::from_secs(10),
        "concurrent too slow: {concurrent:?}"
    );
    drain(&mut rx);

    let _ = std::fs::remove_dir_all(&dir);
}

fn bus2_setup(pipeline: &Arc<MessagePipeline>, engine: &Arc<RulesEngine>) {
    let bus = EventBus::new();
    bus.set_pipeline(pipeline.clone());
    engine.attach(pipeline.clone(), Arc::new(bus), None);
}

fn drain(rx: &mut tokio::sync::broadcast::Receiver<GatewayEvent>) {
    while rx.try_recv().is_ok() {}
}
