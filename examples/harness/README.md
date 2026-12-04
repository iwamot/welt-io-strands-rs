# Strands Harness Agent

Serve a [Strands Harness](https://github.com/strands-agents/harness-sdk/tree/main/harness-rs) agent through Welt. `create_harness` builds a regular `strands::Agent`, so the same `start_reply` and `renderable_events` wiring applies.

This example combines the Harness system prompt, context management, and task tracking with shell, file, and web-fetch tools. A small `current_time` tool makes the approval flow easy to try. `interventions("ask")` pauses tool calls for approval through Welt's buttons or text field.

## Run Locally

Run the agent with [Rust](https://www.rust-lang.org/tools/install):

```sh
git clone https://github.com/iwamot/welt-io-strands-rs.git
cd welt-io-strands-rs/examples/harness
cargo run
```

The server listens on port 8080. Connect Welt using its [local Quick Start](https://github.com/iwamot/welt/tree/v0.12.0#quick-start). The process needs AWS credentials the standard SDK way — environment variables, `AWS_PROFILE`, an SSO session, `aws login`.

`MODEL_ID` defaults to `global.anthropic.claude-sonnet-4-6`. `BEDROCK_REGION` selects the model's region; unset, the model calls go where the AWS SDK resolves one. Enable access to the selected model in Amazon Bedrock.

Ask "What time is it? Use current_time." Approve the pending tool call, then the reply continues with its result. Shell and file tools start in the process's temporary directory. The shell and web-fetch tools run `sh` and `curl`, so the machine needs both. Web fetch can make additional model calls to summarize retrieved content.

## History and Approvals

Keep Welt's `AGENT_MANAGES_HISTORY=false`: each conversation turn creates a fresh agent and uses the Slack history Welt sends. Harness session persistence and long-term memory are disabled with `session(false)` and `memory(false)`. Skills and background tasks are also disabled in this example; configure those in `new_agent()` for your application.

The server retains interrupted agents until their approval answers arrive. Pending approvals are held in process memory, so they are lost when the process exits or AgentCore Runtime recycles the session. Local mode shares one process across sessions; unanswered approvals remain there until it exits.

## Deploy

`Dockerfile` builds the agent together with the adapter in the same checkout, on an image that carries the shell and `curl` the tools run. Deploy it with the [AgentCore CLI](https://github.com/aws/agentcore-cli); the CLI asks for a language, but a container build uses the Dockerfile alone:

```sh
agentcore create --name WeltHarnessExample
cd WeltHarnessExample
git clone https://github.com/iwamot/welt-io-strands-rs.git app/WeltHarnessExample
agentcore add runtime --name WeltHarnessExample --language python \
  --build-config '{"build":"Container","buildContextPath":"app/WeltHarnessExample","dockerfile":"examples/harness/Dockerfile"}'

agentcore deploy
agentcore status --json
```

Set Welt's `AGENT_ARN` to the Runtime ARN reported by `agentcore status`. To invoke the runtime before connecting Slack, follow the [direct CLI invocation example](../agent/README.md#verify-the-deployment).

Remove the runtime when finished:

```sh
agentcore remove runtime --name WeltHarnessExample
agentcore deploy --yes
```
