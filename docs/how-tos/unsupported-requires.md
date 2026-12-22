# Handle missing domains

A manifest can contain several `R` and `O` tags. Inspect the complete set from the verified event. A relay query that filters for known requirements can return an applet with another requirement, or miss one with fewer requirements.

## Explain a refusal

A required domain must be available to this particular document. Let the bridge compute the intersection. For example, a host with a theme service and no relay can explain a missing relay before the webview exists.

```rust
use kehto_nip::VerifiedArtifact;
use kehto_shell::{PreparedNapplet, ShellBridge, ShellError};

fn prepare(
    bridge: &mut ShellBridge,
    applet: &VerifiedArtifact,
) -> Result<PreparedNapplet, String> {
    bridge.prepare_napplet("reader", applet, ["theme"]).map_err(|error| {
        match error {
            ShellError::MissingRequirements(names) => {
                format!("This host cannot provide {}", names.join(", "))
            }
            ShellError::Blocked => "This applet is blocked".to_owned(),
            other => other.to_string(),
        }
    })
}
```

Display publisher-supplied names as plain text. Tell the user which capability is missing and whether the shell can install a provider or change an approval. Keep the document closed until the user has made a decision.

## Separate failure modes

| Situation | What to do |
| --- | --- |
| Missing `O` domain | Continue and let the applet discover the available properties. |
| Service exists but the web binding is absent | Leave it out of the web surface. It may still be useful for a native client. |
| A required interface was denied at admission | Report the denial. A service name alone cannot authorize it. |
| Access to one action was revoked | Cancel affected work. Leave independent operations running. |
| A requested direct source conflicts with required `resource` | Choose mediated access or refuse the launch. See [resource policy](../policies/RESOURCE-PROXY.md). |

A missing `shell` domain is ordinary unless the event explicitly requires it. Other domains work independently. [Domain discovery](../concepts/capability-negotiation.md) explains the distinction between the local namespace and the optional service snapshot.
