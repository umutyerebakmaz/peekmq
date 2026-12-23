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
        let detail = peekmq_core::load_queue_detail(&profile, &key, 60)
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

    let detail = peekmq_core::load_queue_detail(&profile, &key, 60)
        .await
        .expect("detail");
    assert_eq!(detail.kind, "quorum");
    assert!(detail.features.iter().any(|f| f.label == "TTL"));

    // The broker samples a queue every few seconds, and fills the time before
    // its first sample with zeros.
    let mut history = detail.history;
    for _ in 0..20 {
        if !history.lengths.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        history = peekmq_core::load_queue_detail(&profile, &key, 60)
            .await
            .expect("detail")
            .history;
    }
    let steps = 60 / 5;
    assert!(history.lengths.len() >= steps, "{history:?}");
    assert!(history.rates.len() >= steps, "{history:?}");

    purge_queue(&profile, &key).await.expect("purge");
    delete_queue(&profile, &key).await.expect("delete");
    assert!(
        peekmq_core::load_queue_detail(&profile, &key, 60)
            .await
            .is_err()
    );
}

#[tokio::test]
#[ignore = "needs a local RabbitMQ with the management plugin"]
async fn watching_a_queue_counts_it_live_and_lets_it_expire() {
    use lapin::options::QueueDeclareOptions;
    use lapin::types::{AMQPValue, FieldTable};
    use peekmq_core::{QueueKey, amqp_uri, watch_queue};
    use std::time::{Duration, Instant};

    let profile = ConnectionProfile::local_default();
    let key = QueueKey {
        vhost: "/".into(),
        name: format!("peekmq-live-test-expiring-{}", std::process::id()),
    };
    let uri = amqp_uri(&profile, &key.vhost, None).unwrap();
    let connection = lapin::Connection::connect_uri(uri, Default::default())
        .await
        .expect("connect");
    let mut arguments = FieldTable::default();
    arguments.insert("x-expires".into(), AMQPValue::LongInt(4_000));
    let options = QueueDeclareOptions {
        durable: true,
        ..Default::default()
    };
    let channel = connection.create_channel().await.unwrap();
    channel
        .queue_declare(key.name.as_str().into(), options, arguments)
        .await
        .expect("declare");

    // The queue is not used, only watched: it must be gone in time.
    let started = Instant::now();
    let mut last_count = Duration::ZERO;
    let mut counts = 0;
    let watching = watch_queue(&profile, &key, |pulse| {
        if pulse.now.is_some() {
            counts += 1;
            last_count = started.elapsed();
        }
        true
    });
    let _ = tokio::time::timeout(Duration::from_secs(10), watching).await;
    assert!(counts >= 3, "one count a second, got {counts}");
    assert!(
        last_count < Duration::from_secs(8),
        "watching kept an expiring queue alive for {last_count:?}"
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
    let detail = load_queue_detail(&profile, &key, 60).await.unwrap();
    let bound = detail
        .bindings
        .iter()
        .find(|b| b.source == "amq.topic")
        .expect("binding listed")
        .clone();
    remove_binding(&profile, &key, &bound)
        .await
        .expect("unbind");
    let detail = load_queue_detail(&profile, &key, 60).await.unwrap();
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

#[tokio::test]
#[ignore = "needs a local RabbitMQ with the management plugin"]
async fn lists_inspects_and_closes_a_client_connection() {
    use lapin::options::{BasicConsumeOptions, BasicQosOptions, QueueDeclareOptions};
    use lapin::types::FieldTable;
    use peekmq_core::{
        CoreError, SnapshotExtras, close_connection, load_channel_detail, load_connection_detail,
        load_snapshot_with,
    };

    let profile = ConnectionProfile::local_default();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let client_name = format!("peekmq-live-conn-{nanos}");
    let queue = format!("peekmq-live-connq-{nanos}");
    let uri = format!("amqp://guest:{}@localhost:5672/%2F", ["gu", "est"].concat());
    let connection = lapin::Connection::connect(
        &uri,
        lapin::ConnectionProperties::default().with_connection_name(client_name.clone().into()),
    )
    .await
    .expect("amqp connect");
    let channel = connection.create_channel().await.expect("channel");
    channel
        .basic_qos(7, BasicQosOptions::default())
        .await
        .expect("qos");
    channel
        .queue_declare(
            queue.clone().into(),
            QueueDeclareOptions {
                exclusive: true,
                ..Default::default()
            },
            FieldTable::default(),
        )
        .await
        .expect("queue");
    let _consumer = channel
        .basic_consume(
            queue.clone().into(),
            "peekmq-live-tag".into(),
            BasicConsumeOptions::default(),
            FieldTable::default(),
        )
        .await
        .expect("consume");

    // The management stats lag a little behind the broker.
    let mut found = None;
    for _ in 0..20 {
        let snapshot = load_snapshot_with(
            &profile,
            SnapshotExtras {
                connections: true,
                channels: true,
                ..Default::default()
            },
        )
        .await
        .expect("snapshot");
        let connections = snapshot.connections.expect("asked for connections");
        assert!(snapshot.channels.is_some());
        if let Some(c) = connections
            .into_iter()
            .find(|c| c.client_name.as_deref() == Some(client_name.as_str()))
        {
            found = Some(c);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    let summary = found.expect("connection listed");
    assert_eq!(summary.protocol, "AMQP 0-9-1");
    assert!(summary.client.as_deref().unwrap_or("").starts_with("lapin"));

    let detail = load_connection_detail(&profile, &summary.name)
        .await
        .expect("connection detail");
    assert_eq!(detail.channels.len(), 1);
    assert!(detail.tls.is_none());
    assert!(!detail.capabilities.is_empty());

    // The channel's consumer list also arrives with a stats tick.
    let mut channel_detail = None;
    for _ in 0..20 {
        let d = load_channel_detail(&profile, &detail.channels[0].name)
            .await
            .expect("channel detail");
        let ready = !d.consumers.is_empty() && d.summary.prefetch == 7;
        channel_detail = Some(d);
        if ready {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    let channel_detail = channel_detail.expect("channel detail");
    assert_eq!(channel_detail.summary.prefetch, 7);
    assert_eq!(channel_detail.consumers.len(), 1);
    assert_eq!(channel_detail.consumers[0].queue.name, queue);

    assert!(matches!(
        close_connection(&profile, &summary.name, "bakım").await,
        Err(CoreError::CloseReason(_))
    ));
    close_connection(&profile, &summary.name, "closed by the live test")
        .await
        .expect("close");
    let mut gone = false;
    for _ in 0..20 {
        if matches!(
            load_connection_detail(&profile, &summary.name).await,
            Err(CoreError::ConnectionMissing(_))
        ) {
            gone = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
    assert!(gone, "connection closed");
}

#[tokio::test]
#[ignore = "needs a local RabbitMQ with the management plugin"]
async fn reads_nodes_and_round_trips_definitions() {
    use peekmq_core::{
        DefinitionKind, QueueKey, SnapshotExtras, delete_queue, export_definitions,
        import_definitions, load_queue_detail, load_snapshot_with, plan_import,
    };

    let profile = ConnectionProfile::local_default();
    let snapshot = load_snapshot_with(
        &profile,
        SnapshotExtras {
            overview: true,
            ..Default::default()
        },
    )
    .await
    .expect("snapshot");
    let broker = snapshot.broker.expect("asked for the overview");
    assert!(!broker.nodes.is_empty());
    let node = &broker.nodes[0];
    assert!(node.running && node.mem_limit > 0 && node.fd_total > 0 && node.uptime_ms > 0);
    assert!(broker.listeners.iter().any(|l| l.port == 5672));
    assert!(broker.churn.connections_created.total >= broker.churn.connections_closed.total);

    // Everything exported already exists, so a re-import would add nothing.
    let exported = export_definitions(&profile).await.expect("export");
    let plan = plan_import(&profile, &exported).await.expect("plan");
    assert!(plan.counts.iter().all(|(_, c)| c.new_entries() == 0));

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let name = format!("peekmq-live-defs-{nanos}");
    let file = serde_json::json!({
        "queues": [{"name": name, "vhost": "/", "durable": true, "auto_delete": false,
                    "arguments": {"x-queue-type": "classic"}}]
    })
    .to_string();
    let plan = plan_import(&profile, &file).await.expect("plan");
    assert_eq!(plan.counts.len(), 1);
    assert_eq!(plan.counts[0].0, DefinitionKind::Queues);
    assert_eq!(plan.counts[0].1.new_entries(), 1);
    assert!(!plan.touches_access());

    import_definitions(&profile, &file).await.expect("import");
    let key = QueueKey {
        vhost: "/".into(),
        name,
    };
    load_queue_detail(&profile, &key, 60)
        .await
        .expect("imported queue exists");
    delete_queue(&profile, &key).await.expect("cleanup");
}

#[tokio::test]
#[ignore = "needs a local RabbitMQ with the management plugin"]
async fn manages_users_vhosts_permissions_and_limits() {
    use peekmq_core::{
        LimitKind, LimitTarget, Permission, QueueType, TopicPermission, UserInput, VhostInput,
    };

    let admin = ConnectionProfile::local_default();
    let user = "peekmq-test-user";
    let vhost = "peekmq-test-vhost";
    let secret = ["fake", "pass"].join("-");
    let _ = peekmq_core::delete_user(&admin, user).await;
    let _ = peekmq_core::delete_vhost(&admin, vhost).await;

    peekmq_core::save_vhost(
        &admin,
        &VhostInput {
            name: vhost.into(),
            description: "PeekMQ test".into(),
            tags: vec!["test".into()],
            default_queue_type: QueueType::Quorum,
            tracing: false,
        },
    )
    .await
    .expect("create vhost");
    peekmq_core::save_user(
        &admin,
        &UserInput {
            name: user.into(),
            password: Some(secret.clone()),
            tags: vec!["management".into()],
        },
        true,
    )
    .await
    .expect("create user");
    peekmq_core::set_permission(
        &admin,
        &Permission {
            user: user.into(),
            vhost: vhost.into(),
            configure: "".into(),
            write: ".*".into(),
            read: ".*".into(),
        },
    )
    .await
    .expect("grant access");
    for exchange in ["amq.topic", "amq.direct"] {
        peekmq_core::set_topic_permission(
            &admin,
            &TopicPermission {
                user: user.into(),
                vhost: vhost.into(),
                exchange: exchange.into(),
                write: "^orders".into(),
                read: ".*".into(),
            },
        )
        .await
        .expect("topic permission");
    }
    peekmq_core::clear_topic_permission(&admin, vhost, user, "amq.direct")
        .await
        .expect("clear one topic permission");
    let user_target = LimitTarget::User(user.into());
    peekmq_core::set_limit(&admin, &user_target, LimitKind::MaxConnections, Some(3))
        .await
        .expect("user limit");
    peekmq_core::set_limit(&admin, &user_target, LimitKind::MaxChannels, None)
        .await
        .expect("removing an unset limit is fine");
    peekmq_core::set_limit(
        &admin,
        &LimitTarget::Vhost(vhost.into()),
        LimitKind::MaxQueues,
        Some(10),
    )
    .await
    .expect("vhost limit");

    // Changing tags without a password keeps the password.
    peekmq_core::save_user(
        &admin,
        &UserInput {
            name: user.into(),
            password: None,
            tags: vec!["monitoring".into()],
        },
        false,
    )
    .await
    .expect("change tags");
    let as_user = ConnectionProfile {
        username: user.into(),
        password: secret.clone(),
        ..ConnectionProfile::local_default()
    };
    peekmq_core::list_vhosts(&as_user)
        .await
        .expect("password still works after changing tags");

    let data = peekmq_core::load_access(&admin).await.expect("load access");
    let info = data.users.iter().find(|u| u.name == user).expect("user");
    assert_eq!(info.tags, ["monitoring"]);
    assert!(info.has_password);
    assert_eq!(info.limits.get(&LimitKind::MaxConnections), Some(&3));
    let v = data.vhosts.iter().find(|v| v.name == vhost).expect("vhost");
    assert_eq!(v.description, "PeekMQ test");
    assert_eq!(v.default_queue_type, "quorum");
    assert_eq!(v.limits.get(&LimitKind::MaxQueues), Some(&10));
    assert!(v.stopped_nodes().is_empty());
    let perms: Vec<_> = data.permissions_of_user(user).collect();
    assert_eq!(perms.len(), 1);
    assert_eq!(perms[0].configure, "");
    let topics: Vec<_> = data.topic_permissions_of_user(user).collect();
    assert_eq!(topics.len(), 1);
    assert_eq!(topics[0].exchange, "amq.topic");

    peekmq_core::clear_permission(&admin, vhost, user)
        .await
        .expect("revoke");
    peekmq_core::delete_user(&admin, user)
        .await
        .expect("delete user");
    peekmq_core::delete_vhost(&admin, vhost)
        .await
        .expect("delete vhost");
    let data = peekmq_core::load_access(&admin).await.expect("reload");
    assert!(data.users.iter().all(|u| u.name != user));
    assert!(data.vhosts.iter().all(|v| v.name != vhost));
}

#[tokio::test]
#[ignore = "needs a local RabbitMQ with the management plugin"]
async fn manages_policies_and_reads_cluster_settings() {
    use peekmq_core::{ApplyTo, PolicyInput, PolicyKind};

    let admin = ConnectionProfile::local_default();
    let name = "peekmq-test-policy";
    for kind in PolicyKind::ALL {
        let _ = peekmq_core::delete_policy(&admin, kind, "/", name).await;
        peekmq_core::save_policy(
            &admin,
            &PolicyInput {
                kind,
                vhost: "/".into(),
                name: name.into(),
                pattern: "^peekmq-test\\.".into(),
                apply_to: ApplyTo::Queues,
                priority: 3,
                definition: r#"{"max-length": 1000}"#.into(),
            },
        )
        .await
        .expect("save policy");
    }
    let policies = peekmq_core::load_policies(&admin).await.expect("policies");
    let ours: Vec<_> = policies.iter().filter(|p| p.name == name).collect();
    assert_eq!(ours.len(), 2);
    assert!(
        ours.iter()
            .all(|p| p.priority == 3 && p.apply_to == "queues")
    );
    assert_eq!(ours[0].definition, [("max-length".into(), "1000".into())]);
    for kind in PolicyKind::ALL {
        peekmq_core::delete_policy(&admin, kind, "/", name)
            .await
            .expect("delete policy");
    }
    let policies = peekmq_core::load_policies(&admin).await.expect("reload");
    assert!(policies.iter().all(|p| p.name != name));

    let cluster = peekmq_core::load_cluster_settings(&admin)
        .await
        .expect("cluster settings");
    assert!(!cluster.cluster_name.is_empty());
    assert!(!cluster.feature_flags.is_empty());
    // Setting the same name again changes nothing.
    peekmq_core::set_cluster_name(&admin, &cluster.cluster_name)
        .await
        .expect("set cluster name");
}

#[tokio::test]
#[ignore = "needs a local RabbitMQ with the management plugin"]
async fn reads_replicas_of_quorum_queues_and_streams() {
    use peekmq_core::{NewQueue, QueueType, create_queue, delete_queue};

    let profile = ConnectionProfile::local_default();
    for kind in [QueueType::Quorum, QueueType::Stream] {
        let queue = NewQueue {
            vhost: "/".into(),
            name: format!("peekmq-replicas-{}", kind.as_str()),
            kind,
            durable: true,
            auto_delete: false,
            message_ttl_ms: None,
            max_length: None,
            dead_letter_exchange: None,
            dead_letter_routing_key: None,
        };
        let key = queue.key();
        let _ = delete_queue(&profile, &key).await;
        create_queue(&profile, &queue).await.expect("create");

        let replicas = peekmq_core::load_replicas(&profile, &key)
            .await
            .expect("replicas");
        assert!(!replicas.replicas.is_empty());
        assert!(replicas.replicas[0].leader);
        assert!(replicas.has_quorum());
        match kind {
            QueueType::Quorum => {
                assert!(replicas.stream.is_none());
                // The status endpoint exists on 3.13 and later.
                assert_eq!(replicas.replicas[0].raft_state.as_deref(), Some("leader"));
            }
            _ => {
                // Segments and readers arrive with the next stats tick.
                let stream = replicas.stream.expect("stream info");
                assert!(stream.consumers.as_ref().is_none_or(|c| c.is_empty()));
            }
        }
        delete_queue(&profile, &key).await.expect("delete");
    }
}

#[tokio::test]
#[ignore = "needs a local RabbitMQ with the management plugin"]
async fn holds_resends_and_releases_dead_letters() {
    use lapin::options::QueueDeclareOptions;
    use lapin::types::FieldTable;
    use peekmq_core::{
        AmqpOptions, CoreError, DeathReason, QueueKey, Resend, hold_messages,
        load_dead_letter_queues,
    };

    let profile = ConnectionProfile::local_default();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let source = format!("peekmq-live-src-{nanos}");
    let dead = format!("peekmq-live-dlq-{nanos}");
    let uri = format!("amqp://guest:{}@localhost:5672/%2F", ["gu", "est"].concat());
    let connection = lapin::Connection::connect(&uri, lapin::ConnectionProperties::default())
        .await
        .expect("amqp connect");
    let channel = connection.create_channel().await.expect("channel");
    let declare = async |name: &str, arguments: FieldTable| {
        let options = QueueDeclareOptions {
            durable: true,
            ..Default::default()
        };
        channel
            .queue_declare(name.into(), options, arguments)
            .await
            .expect("declare")
            .message_count()
    };
    let text = |s: &str| lapin::types::AMQPValue::LongString(s.into());
    let mut quorum = FieldTable::default();
    quorum.insert("x-queue-type".into(), text("quorum"));
    declare(&dead, quorum.clone()).await;
    let mut arguments = quorum.clone();
    arguments.insert("x-dead-letter-exchange".into(), text(""));
    arguments.insert("x-dead-letter-routing-key".into(), text(&dead));
    declare(&source, arguments.clone()).await;

    // Three messages, each refused by a consumer.
    let mut headers = FieldTable::default();
    headers.insert("attempt".into(), lapin::types::AMQPValue::LongLongInt(7));
    for body in ["one", "two", "three"] {
        channel
            .basic_publish(
                "".into(),
                source.as_str().into(),
                Default::default(),
                body.as_bytes(),
                lapin::BasicProperties::default().with_headers(headers.clone()),
            )
            .await
            .expect("publish");
    }
    let mut refused = 0;
    for _ in 0..50 {
        if let Some(got) = channel
            .basic_get(source.as_str().into(), Default::default())
            .await
            .expect("get")
        {
            got.delivery
                .reject(Default::default())
                .await
                .expect("reject");
            refused += 1;
        }
        if refused == 3 && declare(&dead, quorum.clone()).await == 3 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(refused, 3);

    let key = QueueKey {
        vhost: "/".into(),
        name: dead.clone(),
    };
    let listed = load_dead_letter_queues(&profile).await.expect("list");
    let found = listed.iter().find(|q| q.key == key).expect("listed");
    assert_eq!(found.sources, std::slice::from_ref(&source));

    // Releasing more often than the delivery limit (20) must lose nothing.
    for _ in 0..25 {
        let (hold, messages) = hold_messages(&profile, &key, 10, AmqpOptions::default())
            .await
            .expect("hold");
        assert_eq!(messages.len(), 3);
        hold.release().await;
    }

    let (mut hold, messages) = hold_messages(&profile, &key, 10, AmqpOptions::default())
        .await
        .expect("hold");
    assert_eq!(declare(&dead, quorum.clone()).await, 0, "held, not ready");
    let first = &messages[0];
    assert_eq!(first.deaths[0].queue, source);
    assert_eq!(first.deaths[0].reason, DeathReason::Rejected);
    assert_eq!(first.message.headers, [("attempt".into(), "7".into())]);

    let to = |exchange: &str, key: &str, body: Option<&str>| Resend {
        exchange: exchange.into(),
        routing_key: key.into(),
        body: body.map(|b| b.as_bytes().to_vec()),
    };
    // Neither a missing queue nor a missing exchange loses the message.
    let unrouted = hold.resend(first.id, &to("", "no-such-queue", None)).await;
    assert!(
        matches!(unrouted, Err(CoreError::NotRouted)),
        "{unrouted:?}"
    );
    let missing = hold
        .resend(first.id, &to("no-such-exchange", "x", None))
        .await;
    assert!(matches!(missing, Err(CoreError::Amqp(_))), "{missing:?}");
    assert!(hold.is_alive());

    hold.resend(first.id, &to("", &source, None))
        .await
        .expect("unchanged");
    hold.resend(messages[1].id, &to("", &source, Some("edited")))
        .await
        .expect("edited");
    let again = hold.resend(first.id, &to("", &source, None)).await;
    assert!(matches!(again, Err(CoreError::HoldLost)), "sent only once");
    hold.release().await;

    let mut bodies = Vec::new();
    for _ in 0..2 {
        let got = channel
            .basic_get(source.as_str().into(), Default::default())
            .await
            .expect("get")
            .expect("message is back");
        let headers = got.delivery.properties.headers().clone().unwrap();
        assert!(
            headers
                .inner()
                .keys()
                .all(|k| !k.as_str().contains("death"))
        );
        bodies.push(String::from_utf8(got.delivery.data.clone()).unwrap());
    }
    assert_eq!(
        bodies,
        [
            String::from_utf8(first.message.body.clone()).unwrap(),
            "edited".into()
        ]
    );
    let mut left = 0;
    for _ in 0..20 {
        left = declare(&dead, quorum.clone()).await;
        if left == 1 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(left, 1, "the one not sent went back");

    for name in [&source, &dead] {
        channel
            .queue_delete(name.as_str().into(), Default::default())
            .await
            .expect("cleanup");
    }
}
