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

#[tokio::test]
#[ignore = "needs a local RabbitMQ with the management plugin"]
async fn creates_purges_and_deletes_a_temporary_queue() {
    use peekmq_core::{NewQueue, QueueKey, QueueType, create_queue, delete_queue, purge_queue};

    let profile = ConnectionProfile::local_default();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let queue = NewQueue {
        vhost: "/".into(),
        name: format!("peekmq-live-test-{nanos}"),
        kind: QueueType::Quorum,
        durable: true,
        auto_delete: false,
        message_ttl_ms: Some(60_000),
        max_length: None,
        dead_letter_exchange: None,
        dead_letter_routing_key: None,
    };
    let key: QueueKey = queue.key();

    create_queue(&profile, &queue).await.expect("create");
    let again = create_queue(&profile, &queue).await;
    assert!(again.is_err(), "creating it twice is refused");

    let detail = peekmq_core::load_queue_detail(&profile, &key)
        .await
        .expect("detail");
    assert_eq!(detail.kind, "quorum");
    assert!(detail.features.iter().any(|f| f.label == "TTL"));

    purge_queue(&profile, &key).await.expect("purge");
    delete_queue(&profile, &key).await.expect("delete");
    assert!(
        peekmq_core::load_queue_detail(&profile, &key)
            .await
            .is_err()
    );
}

#[tokio::test]
#[ignore = "needs a local RabbitMQ with the management and shovel plugins"]
async fn publishes_reads_binds_and_moves_messages() {
    use peekmq_core::{
        NewBinding, NewQueue, OutgoingMessage, PayloadEncoding, QueueType, add_binding,
        create_queue, delete_queue, get_messages, list_exchanges, load_queue_detail, move_messages,
        publish_message, remove_binding, shovel_available,
    };

    let profile = ConnectionProfile::local_default();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let queue = |name: String| NewQueue {
        vhost: "/".into(),
        name,
        kind: QueueType::Classic,
        durable: true,
        auto_delete: false,
        message_ttl_ms: None,
        max_length: None,
        dead_letter_exchange: None,
        dead_letter_routing_key: None,
    };
    let source = queue(format!("peekmq-live-src-{nanos}"));
    let target = queue(format!("peekmq-live-dst-{nanos}"));
    create_queue(&profile, &source)
        .await
        .expect("create source");
    create_queue(&profile, &target)
        .await
        .expect("create target");
    let key = source.key();

    // Publish through the default exchange, with headers and a binary body.
    let message = |payload: &str, encoding| OutgoingMessage {
        vhost: "/".into(),
        exchange: String::new(),
        routing_key: key.name.clone(),
        payload: payload.into(),
        encoding,
        persistent: false,
        content_type: Some("application/json".into()),
        headers: "tenant: acme".into(),
    };
    assert!(
        publish_message(&profile, &message("{\"n\":1}", PayloadEncoding::Text))
            .await
            .unwrap()
    );
    assert!(
        publish_message(&profile, &message("AAEC/w==", PayloadEncoding::Base64))
            .await
            .unwrap()
    );
    let mut unrouted = message("x", PayloadEncoding::Text);
    unrouted.routing_key = format!("nobody-{nanos}");
    assert!(!publish_message(&profile, &unrouted).await.unwrap());

    let read = get_messages(&profile, &key, 10).await.expect("get");
    assert_eq!(read.len(), 2);
    assert_eq!(read[0].payload, "{\"n\":1}");
    assert_eq!(
        read[0].headers,
        [("tenant".to_string(), "acme".to_string())]
    );
    assert_eq!(read[1].encoding, PayloadEncoding::Base64);

    // Bind to amq.topic, see it, remove it.
    assert!(
        list_exchanges(&profile, "/")
            .await
            .unwrap()
            .iter()
            .any(|e| e.name == "amq.topic")
    );
    let binding = NewBinding {
        queue: key.clone(),
        exchange: "amq.topic".into(),
        routing_key: "live.#".into(),
        arguments: r#"{"x-test": 1}"#.into(),
    };
    add_binding(&profile, &binding).await.expect("bind");
    let detail = load_queue_detail(&profile, &key).await.unwrap();
    let bound = detail
        .bindings
        .iter()
        .find(|b| b.source == "amq.topic")
        .expect("binding listed")
        .clone();
    remove_binding(&profile, &key, &bound)
        .await
        .expect("unbind");
    let detail = load_queue_detail(&profile, &key).await.unwrap();
    assert!(detail.bindings.iter().all(|b| b.source != "amq.topic"));

    // Move both messages (the requeued ones) to the target.
    if shovel_available(&profile).await.unwrap() {
        move_messages(&profile, &key, &target.name)
            .await
            .expect("move");
        let mut moved = Vec::new();
        for _ in 0..50 {
            moved = get_messages(&profile, &target.key(), 10).await.unwrap();
            if moved.len() == 2 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
        assert_eq!(moved.len(), 2, "both messages moved");
        assert!(
            get_messages(&profile, &key, 10).await.unwrap().is_empty(),
            "source is empty"
        );
        let missing = move_messages(&profile, &key, "peekmq-no-such-queue").await;
        assert!(matches!(
            missing,
            Err(peekmq_core::CoreError::QueueMissing(_))
        ));
    }

    delete_queue(&profile, &key).await.expect("delete source");
    delete_queue(&profile, &target.key())
        .await
        .expect("delete target");
}

#[tokio::test]
#[ignore = "needs a local RabbitMQ with the management plugin"]
async fn creates_lists_publishes_to_and_deletes_an_exchange() {
    use peekmq_core::{
        CoreError, DestinationKind, ExchangeKey, NewBinding, NewExchange, NewQueue,
        OutgoingMessage, PayloadEncoding, QueueType, add_binding, create_exchange, create_queue,
        delete_exchange, delete_queue, list_exchange_types, load_exchange_detail, publish_message,
    };

    let profile = ConnectionProfile::local_default();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let name = format!("peekmq-live-ex-{nanos}");
    let types = list_exchange_types(&profile).await.expect("types");
    assert_eq!(types[..4], ["direct", "fanout", "topic", "headers"]);

    let exchange = NewExchange {
        vhost: "/".into(),
        name: name.clone(),
        kind: "topic".into(),
        durable: true,
        auto_delete: false,
        internal: false,
        alternate_exchange: "amq.fanout".into(),
        arguments: String::new(),
    };
    create_exchange(&profile, &exchange).await.expect("create");
    assert!(matches!(
        create_exchange(&profile, &exchange).await,
        Err(CoreError::ExchangeExists(_))
    ));

    let queue = NewQueue {
        vhost: "/".into(),
        name: format!("peekmq-live-exq-{nanos}"),
        kind: QueueType::Classic,
        durable: true,
        auto_delete: false,
        message_ttl_ms: None,
        max_length: None,
        dead_letter_exchange: None,
        dead_letter_routing_key: None,
    };
    create_queue(&profile, &queue).await.expect("queue");
    add_binding(
        &profile,
        &NewBinding {
            queue: queue.key(),
            exchange: name.clone(),
            routing_key: "order.*".into(),
            arguments: String::new(),
        },
    )
    .await
    .expect("bind");

    let routed = publish_message(
        &profile,
        &OutgoingMessage {
            vhost: "/".into(),
            exchange: name.clone(),
            routing_key: "order.created".into(),
            payload: "{}".into(),
            encoding: PayloadEncoding::Text,
            persistent: false,
            content_type: None,
            headers: String::new(),
        },
    )
    .await
    .expect("publish");
    assert!(routed);

    let snapshot = load_snapshot(&profile).await.expect("snapshot");
    let row = snapshot
        .exchanges
        .iter()
        .find(|e| e.name == name)
        .expect("listed");
    let labels: Vec<&str> = row.features.iter().map(|f| f.label.as_str()).collect();
    assert_eq!(labels, ["D", "AE"]);
    assert!(snapshot.exchanges.iter().any(|e| e.name.is_empty()));

    let key = exchange.key();
    let detail = load_exchange_detail(&profile, &key).await.expect("detail");
    assert_eq!(detail.summary.kind, "topic");
    assert_eq!(detail.outgoing.len(), 1);
    assert_eq!(detail.outgoing[0].destination, queue.name);
    assert_eq!(detail.outgoing[0].destination_kind, DestinationKind::Queue);
    assert!(detail.incoming.is_empty());

    let default = ExchangeKey {
        vhost: "/".into(),
        name: String::new(),
    };
    load_exchange_detail(&profile, &default)
        .await
        .expect("default exchange detail");
    assert!(delete_exchange(&profile, &default).await.is_err());

    delete_exchange(&profile, &key).await.expect("delete");
    assert!(matches!(
        load_exchange_detail(&profile, &key).await,
        Err(CoreError::ExchangeMissing(_))
    ));
    delete_queue(&profile, &queue.key()).await.expect("cleanup");
}
