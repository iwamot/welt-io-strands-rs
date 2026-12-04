# Example Agent

The example agent for [Welt](https://github.com/iwamot/welt): the smallest complete agent that exercises the wire in both directions through welt-io-strands.

## Stack

| Crate | Role |
|-------|------|
| [axum](https://github.com/tokio-rs/axum) | Serves AgentCore Runtime's HTTP contract |
| [Strands Agents SDK](https://github.com/strands-agents/harness-sdk) | Runs the model and the tools |
| welt-io-strands | Adapts the wire to Welt |

## Run Locally

The agent runs on your machine as-is: it serves the HTTP surface AgentCore Runtime expects — `POST /invocations` and `GET /ping` — on port 8080, where Welt's local mode invokes it. Follow [Welt's Quick Start](https://github.com/iwamot/welt/tree/v0.12.0#quick-start) with this agent in place of the Python one.

The agent keeps a run that stops for approval in an S3 bucket until its buttons are answered, so that the answer can resume it in whichever process receives it. [Create the session bucket](#create-the-session-bucket) first, then run the agent with [Rust](https://www.rust-lang.org/tools/install), naming the bucket in `SESSION_BUCKET`:

```sh
git clone https://github.com/iwamot/welt-io-strands-rs.git
cd welt-io-strands-rs/examples/agent
SESSION_BUCKET='<session-bucket>' cargo run
```

The process needs AWS credentials the standard SDK way — environment variables, `AWS_PROFILE`, an SSO session, `aws login` — because the model runs on Amazon Bedrock, and the bucket is in S3. The bucket has to be in the region the AWS SDK resolves (`AWS_REGION`, or the profile's own `region`): the Rust SDK does not follow S3 to another region.

`MODEL_ID` takes any Converse model with access enabled in the Amazon Bedrock console; unset, the agent uses `global.anthropic.claude-sonnet-4-6`. The model is built in one place near the top of `src/main.rs`: `BedrockModel`, which speaks Converse to bedrock-runtime.

`BEDROCK_REGION` sends the model calls to a region of their own — useful locally, when the model access you want is not where your credentials point. Unset, they go where the AWS SDK resolves one.

## Run in a Container

`Dockerfile` builds the agent together with the adapter in the same checkout, so build it from the repository root. The image is built for the platform Docker runs on, linux/arm64 or linux/amd64, and needs no registry login:

```sh
docker build -f examples/agent/Dockerfile -t welt-example .
```

Inside the container there is no AWS profile or login session to read, so hand it credentials as environment variables:

```sh
aws configure export-credentials --format env-no-export > credentials.env
docker run --rm -p 8080:8080 --env-file credentials.env \
  -e AWS_REGION='<region>' -e SESSION_BUCKET='<session-bucket>' welt-example
```

The exported credentials expire with the session they came from; export them again when they do, and delete `credentials.env` when you are done.

## Create the Session Bucket

Create a bucket for the runs that wait for approval, and let S3 remove the ones nobody answers after a week:

```sh
aws s3 mb 's3://<session-bucket>' --region '<region>'
aws s3api put-bucket-lifecycle-configuration --bucket '<session-bucket>' \
  --lifecycle-configuration '{"Rules":[{"ID":"expire-interrupted","Filter":{"Prefix":"interrupted/"},"Status":"Enabled","Expiration":{"Days":7}}]}'
```

The agent reads and writes objects under `interrupted/` only. It may also look for a run that is no longer there, after a second press or a week's silence, and S3 reports that as missing rather than forbidden only to a role that may list the bucket. Save this policy as `session-policy.json`; the deploy steps below attach it to the agent's role:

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

## Deploy to AgentCore Runtime

Deploy with the [AgentCore CLI](https://github.com/aws/agentcore-cli). The repository is cloned into the project, and the runtime builds `examples/agent/Dockerfile` with the clone as its build context, the same build as above. The CLI asks for a language, but a container build uses the Dockerfile alone:

```sh
agentcore create --name WeltExample
cd WeltExample
git clone https://github.com/iwamot/welt-io-strands-rs.git app/WeltExample
agentcore add runtime --name WeltExample --language python \
  --build-config '{"build":"Container","buildContextPath":"app/WeltExample","dockerfile":"examples/agent/Dockerfile"}' \
  --environment-variables '{"SESSION_BUCKET":"<session-bucket>"}'

agentcore deploy
```

`deploy` builds the image in AWS CodeBuild, for ARM64, which is what AgentCore Runtime runs by default, then creates the runtime. Expect it to take a while: building the image, which compiles the agent and its dependencies, is the longest single step, and creating the AWS resources around it takes about as long again.

Then let the runtime's role use the bucket. `agentcore status --json` reports the agent runtime ARN; use the ID after `runtime/` in it as `<runtime-id>`, and its region as `<runtime-region>`:

```sh
role=$(aws bedrock-agentcore-control get-agent-runtime --region '<runtime-region>' \
  --agent-runtime-id '<runtime-id>' --query roleArn --output text)
aws iam put-role-policy --role-name "${role##*/}" \
  --policy-name welt-session-bucket --policy-document file://session-policy.json
```

The agent uses `global.anthropic.claude-sonnet-4-6`, so enable access for it in the Amazon Bedrock console, in the region you deployed to, or point the `MODEL_ID` environment variable at another Converse model — and `BEDROCK_REGION` at another region, to leave the model access where it already is. Both go in the `--environment-variables` JSON object on `agentcore add runtime`, next to `SESSION_BUCKET`. Welt's `AGENT_ARN` points at the agent runtime ARN.

### Verify the Deployment

Invoke the agent directly, with the same `messages` envelope Welt sends:

```sh
echo '{"messages":[{"role":"user","content":[{"text":"Say hello in one sentence."}]}]}' > payload.json
aws bedrock-agentcore invoke-agent-runtime --region '<runtime-region>' \
  --agent-runtime-arn '<agent-runtime-arn>' \
  --runtime-session-id manual-check-0000000000000000000000 \
  --content-type application/json --accept text/event-stream \
  --payload fileb://payload.json reply.txt
cat reply.txt
```

Each `data:` line of `reply.txt` is one event, and the `data` field of an event carries a text chunk of the reply.

### Remove the Deployment

Take the bucket policy off the runtime's role, then take the runtime out of the project and deploy the empty project, which deletes the CloudFormation stack, `AgentCore-WeltExample-default`:

```sh
aws iam delete-role-policy --role-name "${role##*/}" --policy-name welt-session-bucket
agentcore remove runtime --name WeltExample
agentcore deploy --yes
```

## AWS Lambda Web Functions

The agent does not run on [Lambda Web Functions](https://docs.aws.amazon.com/lambda/latest/dg/web-functions.html) yet. Web Functions take code as a .zip for one of their managed language runtimes, [Node.js or Python](https://docs.aws.amazon.com/lambda/latest/dg/web-functions-runtimes.html), and offer neither an OS-only runtime nor a container image, which is where a compiled Rust binary would run.

The agent deploys the way the [Strands example](https://github.com/iwamot/welt-io-strands/tree/main/examples/agent#deploy-to-aws-lambda-web-functions) does once Web Functions offer either.

## Tools

- `current_time` — the minimal tool: plain text streaming, nothing else. Ask "what time is it?" to see tool use in the thread.
- `create_sample_file` — writes a small CSV and returns it as a document block, which the model reads and Welt uploads to the thread. Its name carries a random tail (`sample-3f2a1b9c.csv`) because a document's name has to be unique across the run. Ask it for a sample file.
- `sample_dangerous_action` — a pretend dangerous action (no side effects, no extra AWS permissions) that pauses for human approval: Welt renders the pause as **Approve** / **Cancel** buttons plus a free-text field in the Slack thread, and whichever answer comes first — a press, or typed text — resumes the run. Ask "deploy to prod", then press a button or type something like "not now". See [Welt's Interrupts doc](https://github.com/iwamot/welt/blob/v0.12.0/docs/interrupts.md) for the round trip.
- `sample_draft_report` — drafts a small report, pauses to show it for approval, and on approval returns it as a markdown file (`report-8f3a2c1d.md`, tailed for the same reason). Drafting before the pause is the Strands interrupt pitfall: an interrupted tool re-executes from its start on resume, so the drafting is memoized on the tool use id and the published file stays identical to the approved draft. The draft is timestamped, so a silent redraft would show. Ask "draft a report about apples", then answer the buttons.

The tools that produce files are named in `FILES_FROM` — that is what puts their files in the thread, and a tool left out of it would hand its files to the model alone.

## Optional: File Input

The agent can also read files uploaded to Slack — disabled by default. To try it, set in Welt's `.env`:

```sh
FILE_INPUT_MODALITIES=image,document
```

These two are what the agent's model, `global.anthropic.claude-sonnet-4-6`, accepts; `video` needs a model that takes Converse video input — see [supported foundation models](https://docs.aws.amazon.com/bedrock/latest/userguide/model-cards.html) and [Welt's Files doc](https://github.com/iwamot/welt/blob/v0.12.0/docs/files.md).
