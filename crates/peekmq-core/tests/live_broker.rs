//! Runs against a real RabbitMQ on localhost:15672 (guest / guest).
//! Skipped by default: `cargo test -p peekmq-core -- --ignored`

use peekmq_core::{ConnectionProfile, load_snapshot};

#[tokio::test]
#[ignore = "needs a local RabbitMQ with the management plugin"]
async fn loads_cluster_and_queues_from_local_broker() {
    let snapshot = load_snapshot(&ConnectionProfile::local_default())
        .await
        .expect("local broker reachable with guest/guest");

    let cluster = &snapshot.cluster;
    assert!(!cluster.rabbitmq_version.is_empty());
    assert!(!cluster.erlang_version.is_empty());
    assert_eq!(cluster.queues as usize, snapshot.queues.len());
    for q in &snapshot.queues {
        assert!(q.ready <= q.messages);
        assert!(q.publish_rate >= 0.0 && q.deliver_rate >= 0.0);
    }
    println!(
        "{} (RabbitMQ {}): {} queues, publish {:.1}/s, deliver {:.1}/s",
        cluster.cluster_name,
        cluster.rabbitmq_version,
        snapshot.queues.len(),
        cluster.publish_rate,
        cluster.deliver_rate
    );
}

#[tokio::test]
#[ignore = "needs a local RabbitMQ with the management plugin"]
async fn wrong_password_is_reported_not_panicked() {
    let profile = ConnectionProfile {
        password: "definitely-wrong".into(),
        ..ConnectionProfile::local_default()
    };
    let err = load_snapshot(&profile).await.expect_err("401 from the API");
    assert!(!err.to_string().is_empty());
    assert!(!err.to_string().contains("definitely-wrong"));
}

#[tokio::test]
#[ignore = "needs a local RabbitMQ with the management plugin"]
async fn loads_every_queue_detail_from_local_broker() {
    let profile = ConnectionProfile::local_default();
    let snapshot = load_snapshot(&profile).await.expect("snapshot");
    for q in &snapshot.queues {
        let key = peekmq_core::QueueKey {
            vhost: q.vhost.clone(),
            name: q.name.clone(),
        };
        let detail = peekmq_core::load_queue_detail(&profile, &key)
            .await
            .unwrap_or_else(|e| panic!("{}: {e}", q.name));
        assert_eq!(detail.key, key);
        assert!(
            detail.bindings.iter().any(|b| b.is_default_exchange()),
            "{} has the default exchange binding",
            q.name
        );
    }
}
