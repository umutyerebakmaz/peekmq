use rabbitmq_http_client::responses::Overview;

/// Cluster-wide numbers for the metric cards and the status bar.
#[derive(Clone, Debug, PartialEq)]
pub struct ClusterSummary {
    pub cluster_name: String,
    pub node: String,
    pub rabbitmq_version: String,
    pub erlang_version: String,
    /// Messages published per second, across the cluster.
    pub publish_rate: f64,
    /// Messages delivered (or fetched) per second, across the cluster.
    pub deliver_rate: f64,
    pub messages: u64,
    pub ready: u64,
    pub unacked: u64,
    pub consumers: u64,
    pub queues: u64,
    pub connections: u64,
    pub channels: u64,
}

impl From<&Overview> for ClusterSummary {
    fn from(o: &Overview) -> Self {
        let stats = &o.message_stats;
        Self {
            cluster_name: o.cluster_name.clone(),
            node: o.node.clone(),
            rabbitmq_version: o.rabbitmq_version.clone(),
            erlang_version: o.erlang_version.clone(),
            publish_rate: stats.publishing_details.as_ref().map_or(0.0, |r| r.rate),
            deliver_rate: stats.delivery_details.as_ref().map_or(0.0, |r| r.rate),
            messages: o.queue_totals.messages,
            ready: o.queue_totals.messages_ready_for_delivery,
            unacked: o
                .queue_totals
                .messages_delivered_but_unacknowledged_by_consumers,
            consumers: o.object_totals.consumers,
            queues: o.object_totals.queues,
            connections: o.object_totals.connections,
            channels: o.object_totals.channels,
        }
    }
}
