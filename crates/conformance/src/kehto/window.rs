//! One private test process per explicitly opened browser probe.

use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, ChildStdin, ChildStdout, Stdio},
};

use kehto_shell::{PreparedNapplet, WEB_PROJECTION_JS};
use serde_json::{Value, json};

use super::{BrowserOptions, KehtoSession, render_wire_tap, verified_probe};
use crate::{
    BootstrapFault, OpenedProbe, ProbeEndpoint, ProbeManifest, ProbePlan, ProbeSpec, ProbeStep,
    ProbeWindow, TargetSession,
};

struct Window {
    process: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
}

fn diagnostic(error: std::io::Error) -> String {
    error.to_string()
}

impl Window {
    fn launch(
        options: &BrowserOptions,
        document: &PreparedNapplet,
        fault: Option<BootstrapFault>,
    ) -> Result<Self, String> {
        let mut process = (options.driver)()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(diagnostic)?;
        let mut window = Self {
            input: process.stdin.take(),
            output: BufReader::new(process.stdout.take().expect("piped browser output")),
            process,
        };
        window.write(&json!({"interactive":true,"fault":fault,"srcdoc":document.srcdoc,
            "projection":WEB_PROJECTION_JS,"tap":render_wire_tap(),"domains":document.environment.capabilities.domains,
            "timeout":options.ready_timeout_ms,"settle":options.settle_ms,"port":options.port}))?;
        Ok(window)
    }

    fn write(&mut self, command: &Value) -> Result<(), String> {
        writeln!(
            self.input.as_mut().expect("held browser input"),
            "{command}"
        )
        .map_err(diagnostic)
    }

    fn read(&mut self) -> Result<Value, String> {
        let mut line = String::new();
        self.output.read_line(&mut line).map_err(diagnostic)?;
        let response: Value = serde_json::from_str(&line).map_err(|error| error.to_string())?;
        if response["op"] == "error" {
            return Err(response["message"].to_string());
        }
        Ok(response)
    }
}

impl ProbeWindow for Window {
    fn command(&mut self, command: &Value) -> Result<Value, String> {
        self.write(command)?;
        let next = self.read()?;
        if next["op"] != "observed" {
            return Err("Expected browser observation".into());
        }
        Ok(next["evidence"].clone())
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        let _ = self.write(&json!({"op":"close"}));
        self.input.take();
        let _ = self.process.wait();
    }
}

impl KehtoSession {
    fn browser_options(&self) -> Option<&BrowserOptions> {
        self.scope.as_ref()?.browser.as_ref()
    }

    pub(super) fn open_window(&mut self, spec: &ProbeSpec) -> Result<OpenedProbe, String> {
        let Some(options) = self.browser_options().cloned() else {
            return Ok((self.load_probe(spec)?, None));
        };
        let artifact = verified_probe(spec.manifest);
        let mut document = self
            .bridge
            .prepare_napplet(&spec.label, &artifact, &spec.grants)
            .map_err(|error| error.to_string())?;
        self.tamper.srcdoc(&mut document.srcdoc, spec);
        let frame = document.frame_id;
        let result = (|| {
            let mut window = Window::launch(&options, &document, None)?;
            if window.read()?["op"] != "hello" {
                return Err("Expected an authenticated document handoff".into());
            }
            let admitted = self.bind_document(spec, &artifact, document);
            let accepted = matches!(admitted, ProbeEndpoint::Bound(_));
            window.write(&json!(accepted))?;
            let controller: Box<dyn ProbeWindow> = Box::new(window);
            Ok((admitted, accepted.then_some(controller)))
        })();
        if result.is_err() {
            self.bridge.close_frame(frame);
        }
        result
    }

    pub(super) fn rogue(&mut self, plan: &ProbePlan) -> Result<Option<Value>, String> {
        if self.browser_options().is_none() {
            return Ok(None);
        }
        let mut requests = Vec::new();
        for step in &plan.steps {
            match step {
                ProbeStep::Send { envelope } => requests.push(envelope),
                ProbeStep::Quiet { .. } => {}
                _ => return Err("An unregistered plan supports only send and quiet".into()),
            }
        }
        let spec =
            ProbeSpec::new("browser-rogue-observer", ["theme"]).with_manifest(ProbeManifest::Named);
        let (_, window) = self.open_window(&spec)?;
        let result = window
            .ok_or("Could not observe the unregistered probe".to_string())
            .and_then(|mut window| window.command(&json!({"op":"rogue","requests":requests})));
        self.destroy_endpoint(&spec.label);
        result.map(Some)
    }

    pub(super) fn faulted(
        &mut self,
        spec: &ProbeSpec,
        fault: BootstrapFault,
    ) -> Result<Option<Value>, String> {
        let Some(options) = self.browser_options().cloned() else {
            return Ok(None);
        };
        let mut document = self
            .bridge
            .prepare_napplet(&spec.label, &verified_probe(spec.manifest), &spec.grants)
            .map_err(|error| error.to_string())?;
        self.tamper.srcdoc(&mut document.srcdoc, spec);
        let frame = document.frame_id;
        let result = (|| {
            let response = Window::launch(&options, &document, Some(fault))?.read()?;
            let status = &response["evidence"];
            let reason = serde_json::from_value(status["reason"].clone())
                .map_err(|error| error.to_string())?;
            let mut retired =
                self.retire_trial(frame, &spec.label, reason, status["frameRemoved"] == true);
            retired["fault"] = json!(fault);
            retired["attempts"] = status["attempts"].clone();
            retired["answered"] = status["answered"].clone();
            Ok(Some(retired))
        })();
        if result.is_err() {
            self.bridge.close_frame(frame);
        }
        result
    }
}
