//! Keep one generation of a read or a pending scoped plan per window and request ID.
use super::*;

pub(super) struct PendingRead {
    endpoint: ServiceEndpoint,
    selected: Option<Box<dyn OutboxRouter>>,
    poll: OutboxReadPlanPoller,
    request: ReadRequest,
    kind: String,
}

fn failed(id: &str, live: bool, request: &ReadRequest, result: OutboxResult) -> Value {
    if live {
        closed(id, result.error.as_deref())
    } else {
        read_result(id, request.event_id.as_deref(), result)
    }
}

pub(super) struct ActiveRead {
    endpoint: Option<ServiceEndpoint>,
    signal: ApprovalSignal,
    reader: Reader,
}

enum Reader {
    Query {
        stream: Box<dyn OutboxQueryStream>,
        event_id: Option<String>,
        partial: bool,
    },
    Live(Box<dyn OutboxRouterSubscription>),
}

impl Drop for ActiveRead {
    fn drop(&mut self) {
        self.signal.cancel();
        match &mut self.reader {
            Reader::Query { stream, .. } => {
                stream.close();
            }
            Reader::Live(subscription) => subscription.close(),
        }
    }
}

struct ProjectedSubscription<'a> {
    sub_id: &'a str,
    signal: &'a ApprovalSignal,
    send: &'a mut dyn FnMut(Value),
    done: bool,
}

impl OutboxSubscriptionSink for ProjectedSubscription<'_> {
    fn event(&mut self, result: Value) {
        if !self.done && !self.signal.aborted() {
            (self.send)(json!({"type":"outbox.event","subId":self.sub_id,"result":result}));
        }
    }
    fn closed(&mut self, reason: Option<&str>) {
        if !self.done {
            self.done = true;
            let reason = if self.signal.aborted() {
                Some(POLICY_DENIED)
            } else {
                reason
            };
            (self.send)(closed(self.sub_id, reason));
        }
    }
}

impl ActiveRead {
    fn poll(&mut self, id: &str, send: &mut dyn FnMut(Value)) -> bool {
        match &mut self.reader {
            Reader::Live(sub) => {
                let mut sink = ProjectedSubscription {
                    sub_id: id,
                    signal: &self.signal,
                    send,
                    done: false,
                };
                if !self.signal.aborted() {
                    sub.poll(&mut sink);
                }
                if self.signal.aborted() {
                    sink.closed(Some(POLICY_DENIED));
                }
                !sink.done
            }
            Reader::Query {
                stream,
                event_id,
                partial,
            } => {
                let result = if self.signal.aborted() {
                    None
                } else {
                    stream.poll(&mut |_| {})
                };
                let answer = if self.signal.aborted() {
                    OutboxResult::failure(POLICY_DENIED, false)
                } else if let Some(mut result) = result {
                    result.incomplete |= *partial;
                    result
                } else {
                    return true;
                };
                send(read_result(id, event_id.as_deref(), answer));
                false
            }
        }
    }

    pub(super) fn drain(
        &mut self,
        window: &str,
        id: &str,
        send: &mut dyn FnMut(&str, Value),
    ) -> bool {
        let Some(endpoint) = self.endpoint.clone() else {
            return self.poll(id, &mut |v| send(window, v));
        };
        if !endpoint.is_current() {
            return false;
        }
        let live = matches!(self.reader, Reader::Live(_));
        self.poll(id, &mut |v| {
            if live {
                endpoint.push(v);
            } else {
                endpoint.reply(v);
            }
        })
    }
}

fn network_error(error: String) -> OutboxResult {
    let reason = if error == TIMEOUT {
        TIMEOUT
    } else {
        UNAVAILABLE
    };
    OutboxResult::failure(reason, true)
}

fn start_read(
    router: &mut dyn OutboxRouter,
    scope: Option<&Scoped<'_>>,
    window: &str,
    kind: &str,
    request: &ReadRequest,
    planned: Option<Result<OutboxRelayPlan, String>>,
) -> Result<(Reader, ApprovalSignal), OutboxResult> {
    let ReadRequest {
        filters,
        options,
        event_id,
    } = request;
    let live = kind == SUBSCRIBE;
    let Some(scope) = scope else {
        let reader = if live {
            Reader::Live(router.subscribe(filters, options).map_err(network_error)?)
        } else {
            Reader::Query {
                stream: router
                    .query_stream(filters, options)
                    .map_err(network_error)?,
                event_id: event_id.clone(),
                partial: false,
            }
        };
        return Ok((reader, ApprovalSignal::default()));
    };
    let plan = planned
        .unwrap_or_else(|| router.plan_read(filters, options))
        .map_err(network_error)?;
    let plan = scope
        .capture(plan)
        .map_err(|_| OutboxResult::failure(UNAVAILABLE, true))?;
    let signal = scope
        .approve(window, kind, &plan)
        .map_err(|why| OutboxResult::failure(why, false))?;
    let reader = if live {
        Reader::Live(
            router
                .subscribe_with_plan(filters, options, &plan, signal.clone())
                .map_err(network_error)?,
        )
    } else {
        let stream = router
            .query_with_plan(filters, options, &plan, signal.clone())
            .map_err(network_error)?;
        Reader::Query {
            stream,
            event_id: event_id.clone(),
            partial: plan.partial,
        }
    };
    Ok((reader, signal))
}

impl OutboxService {
    pub(super) fn poll_plans(&mut self) {
        let Some(scope) = Scoped::new(self.runtime.as_ref()) else {
            return;
        };
        let default = &mut *self.options.router;
        self.planning.retain(|key, pending| {
            if !pending.endpoint.is_current() {
                return false;
            }
            let Some(plan) = (pending.poll)() else {
                return true;
            };
            let router = pending.selected.as_deref_mut().unwrap_or(default);
            let (window, id, live) = key;
            match start_read(
                router,
                Some(&scope),
                window,
                &pending.kind,
                &pending.request,
                Some(plan),
            ) {
                Ok((reader, signal)) => {
                    let endpoint = Some(pending.endpoint.clone());
                    self.reads.insert(
                        key.clone(),
                        ActiveRead {
                            endpoint,
                            reader,
                            signal,
                        },
                    );
                }
                Err(error) => {
                    pending
                        .endpoint
                        .reply(failed(id, *live, &pending.request, error));
                }
            }
            false
        });
    }

    pub(super) fn read(
        &mut self,
        window: &str,
        msg: &Value,
        kind: &str,
        id: &str,
        send: &mut dyn FnMut(Value),
    ) {
        let live = kind == SUBSCRIBE;
        let key = (window.to_owned(), id.to_owned(), live);
        self.reads.remove(&key);
        self.planning.remove(&key);
        let scope = Scoped::new(self.runtime.as_ref());
        let request = guard_hints(msg, scope.is_some()).and_then(|_| ReadRequest::parse(msg));
        let request = match request {
            Ok(request) => request,
            Err(error) => {
                send(rejected(kind, id, error));
                return;
            }
        };
        if scope.is_none() {
            self.warning.warn_once(LEGACY);
        }
        let mut selected = self
            .options
            .select(window, self.runtime.as_ref(), kind == QUERY);
        if let Some(router) = &mut selected
            && let Some(runtime) = &self.runtime
        {
            router.set_delivery_waker(runtime.delivery_waker());
        }
        let router = selected.as_deref_mut().unwrap_or(&mut *self.options.router);
        let endpoint = self.runtime.as_ref().and_then(|ctx| ctx.endpoint(window));
        if scope.is_some()
            && let Some(target) = endpoint.clone()
            && let Some(poll) = router.plan_read_async(&request.filters, &request.options)
        {
            self.planning.insert(
                key,
                PendingRead {
                    endpoint: target,
                    selected,
                    poll,
                    request,
                    kind: kind.into(),
                },
            );
            return;
        }
        let (reader, signal) =
            match start_read(router, scope.as_ref(), window, kind, &request, None) {
                Ok(active) => active,
                Err(result) => {
                    send(failed(id, live, &request, result));
                    return;
                }
            };
        let mut active = ActiveRead {
            endpoint,
            reader,
            signal,
        };
        if active.poll(id, send) {
            self.reads.insert(key, active);
        }
    }
}
