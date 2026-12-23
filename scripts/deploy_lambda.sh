#!/usr/bin/env bash
# Points the function at one image and checks that the site serves it. When it
# does not, puts the previous image back and fails (SECURITY.md SEC-048).
#
# FUNCTION_NAME  the function
# IMAGE_URI      repository@sha256:… of the image to run
# SITE_URL       the public home page
# STAMP          the release stamp that the home page must show
set -euo pipefail

# Only the image, never the whole answer: the function's configuration holds
# ORIGIN_SECRET, and these logs are public.
current_image() {
  aws lambda get-function --function-name "$FUNCTION_NAME" --query Code.ResolvedImageUri --output text
}

point_at() {
  local resolved
  aws lambda update-function-code --function-name "$FUNCTION_NAME" --image-uri "$1" \
    --query '[FunctionName,LastUpdateStatus]' --output text || return 1
  aws lambda wait function-updated --function-name "$FUNCTION_NAME" || return 1
  resolved="$(current_image)" || return 1
  [ "${resolved##*@}" = "${1##*@}" ] || return 1
  echo "the function runs ${resolved##*@}"
}

# CloudFront keeps an origin error for 10 seconds, so quick attempts would all
# read the same one. These take two minutes, or five when the site hangs.
serves_release() {
  local page
  for _ in $(seq 12); do
    page="$(curl -fsS --max-time 15 "$SITE_URL")" || page=
    [[ "$page" == *"$STAMP"* ]] && return 0
    sleep 10
  done
  return 1
}

# `deploy_lambda.sh restore IMAGE` only puts an image back. The interrupted
# update may still be running, and Lambda refuses a second one meanwhile.
if [ "${1:-}" = restore ]; then
  aws lambda wait function-updated --function-name "$FUNCTION_NAME" || true
  point_at "$2" && exit 0
  echo "::error::the previous image was not restored: do it by hand"
  exit 1
fi

previous="$(current_image)"
[[ "$previous" == *@sha256:* ]] || { echo "::error::cannot read the image to go back to"; exit 1; }
# For the workflow's restore step, which runs when this script is stopped.
echo "previous=$previous" >> "${GITHUB_OUTPUT:-/dev/null}"

if point_at "$IMAGE_URI" && serves_release; then
  echo "$SITE_URL serves $STAMP"
  exit 0
fi

echo "::error::$SITE_URL does not serve $STAMP: going back to ${previous##*@}"
point_at "$previous" || echo "::error::the previous image was not restored: do it by hand"
exit 1
