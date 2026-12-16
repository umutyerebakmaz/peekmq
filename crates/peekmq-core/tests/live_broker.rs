//! Runs against a real RabbitMQ on localhost:15672 (guest / guest).
//! Skipped by default: `cargo test -p peekmq-core -- --ignored`

use peekmq_core::{ConnectionProfile, load_queues};

#[tokio::test]
#[ignore = "needs a local RabbitMQ with the management plugin"]
async fn loads_cluster_and_queues_from_local_broker() {
    let (cluster, queues) = load_queues(&ConnectionProfile::local_default())
        .await
        .expect("local broker reachable with guest/guest");

    assert!(!cluster.rabbitmq_version.is_empty());
    for q in &queues {
        assert!(q.ready <= q.messages);
    }
    println!(
        "{} (RabbitMQ {}): {} queues",
        cluster.cluster_name,
        cluster.rabbitmq_version,
        queues.len()
    );
}

#[tokio::test]
#[ignore = "needs a local RabbitMQ with the management plugin"]
async fn wrong_password_is_reported_not_panicked() {
    let profile = ConnectionProfile {
        password: "definitely-wrong".into(),
        ..ConnectionProfile::local_default()
    };
    let err = load_queues(&profile).await.expect_err("401 from the API");
    assert!(!err.to_string().is_empty());
}
