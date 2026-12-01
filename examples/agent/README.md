# Example Agent

The example agent for [Welt](https://github.com/iwamot/welt): the smallest complete agent that exercises the wire in both directions through welt-io-strands.

## Stack

| Crate | Role |
|-------|------|
| [axum](https://github.com/tokio-rs/axum) | Serves AgentCore Runtime's HTTP contract |
| [Strands Agents SDK](https://github.com/strands-agents/harness-sdk) | Runs the model and the tools |
| welt-io-strands | Adapts the wire to Welt |

## Run Locally

The agent runs on your machine as-is: it serves the HTTP surface AgentCore Runtime expects — `POST /invocations` and `GET /ping` — on port 8080, where Welt's local mode invokes it. Follow [Welt's Quick Start](https://github.com/iwamot/welt#quick-start) with this agent in place of the Python one.

The agent keeps a run that stops for approval in an S3 bucket until its buttons are answered, so that the answer can resume it in whichever process receives it. [Create the session bucket](#create-the-session-bucket) first, then run the agent with [Rust](https://www.rust-lang.org/tools/install), naming the bucket in `SESSION_BUCKET`:

```sh
git clone https://github.com/iwamot/welt-io-strands-rs.git
cd welt-io-strands-rs/examples/agent
SESSION_BUCKET='<session-bucket>' cargo run
```

The process needs AWS credentials the standard SDK way — environment variables, `AWS_PROFILE`, an SSO session, `aws login` — because the model runs on Amazon Bedrock, and the bucket is in S3. The bucket has to be in the region the AWS SDK resolves (`AWS_REGION`, or the profile's own `region`): the Rust SDK does not follow S3 to another region.

`MODEL_ID` takes any Converse model with access enabled in the Amazon Bedrock console; unset, the agent uses `global.anthropic.claude-sonnet-4-6`. The model is built in one place near the top of `src/main.rs`: `BedrockModel`, which speaks Converse to bedrock-runtime.

`BEDROCK_REGION` sends the model calls to a region of their own — useful locally, when the model access you want is not where your credentials point. Unset, they go where the AWS SDK resolves one.

## Create the Session Bucket

Create a bucket for the runs that wait for approval, and let S3 remove the ones nobody answers after a week:

```sh
aws s3 mb 's3://<session-bucket>' --region '<region>'
aws s3api put-bucket-lifecycle-configuration --bucket '<session-bucket>' \
  --lifecycle-configuration '{"Rules":[{"ID":"expire-interrupted","Filter":{"Prefix":"interrupted/"},"Status":"Enabled","Expiration":{"Days":7}}]}'
```

The agent reads and writes objects under `interrupted/` only. It may also look for a run that is no longer there, after a second press or a week's silence, and S3 reports that as missing rather than forbidden only to a role that may list the bucket. A role that runs the agent needs this policy:

```json
{
  "Version": "2012-10-17",
  "Statement": [
    {
      "Effect": "Allow",
      "Action": ["s3:GetObject", "s3:PutObject", "s3:DeleteObject"],
      "Resource": "arn:aws:s3:::<session-bucket>/interrupted/*"
    },
    {
      "Effect": "Allow",
      "Action": "s3:ListBucket",
      "Resource": "arn:aws:s3:::<session-bucket>"
    }
  ]
}
```

## Tools

- `current_time` — the minimal tool: plain text streaming, nothing else. Ask "what time is it?" to see tool use in the thread.
- `create_sample_file` — writes a small CSV and returns it as a document block, which the model reads and Welt uploads to the thread. Its name carries a random tail (`sample-3f2a1b9c.csv`) because a document's name has to be unique across the run. Ask it for a sample file.
- `sample_dangerous_action` — a pretend dangerous action (no side effects, no extra AWS permissions) that pauses for human approval: Welt renders the pause as **Approve** / **Cancel** buttons plus a free-text field in the Slack thread, and whichever answer comes first — a press, or typed text — resumes the run. Ask "deploy to prod", then press a button or type something like "not now". See [Welt's Interrupts doc](https://github.com/iwamot/welt/blob/main/docs/interrupts.md) for the round trip.
- `sample_draft_report` — drafts a small report, pauses to show it for approval, and on approval returns it as a markdown file (`report-8f3a2c1d.md`, tailed for the same reason). Drafting before the pause is the Strands interrupt pitfall: an interrupted tool re-executes from its start on resume, so the drafting is memoized on the tool use id and the published file stays identical to the approved draft. The draft is timestamped, so a silent redraft would show. Ask "draft a report about apples", then answer the buttons.

The tools that produce files are named in `FILES_FROM` — that is what puts their files in the thread, and a tool left out of it would hand its files to the model alone.

## Optional: File Input

The agent can also read files uploaded to Slack — disabled by default. To try it, set in Welt's `.env`:

```sh
FILE_INPUT_MODALITIES=image,document
```

These two are what the agent's model, `global.anthropic.claude-sonnet-4-6`, accepts; `video` needs a model that takes Converse video input — see [supported foundation models](https://docs.aws.amazon.com/bedrock/latest/userguide/model-cards.html) and [Welt's Files doc](https://github.com/iwamot/welt/blob/main/docs/files.md).
