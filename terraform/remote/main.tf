# The relay that reaches the hub from outside the home: AWS IoT Core, with
# the hub's own CA registered so phones log in with the certificate they got
# when they paired. See hub/src/relay/ and deploy/README.md.
#
# Run it with apply.ps1 (it gets the hub's certificates first), not
# `terraform apply`.
terraform {
  required_version = "1.5.7" # as tf:fmt in mise.toml
  required_providers {
    aws = {
      source  = "hashicorp/aws"
      version = "5.100.0"
    }
  }
  backend "s3" {
    bucket = "nicks-terraform-states"
    key    = "home_command/remote/terraform.tfstate"
    region = "ap-southeast-2"
  }
}

locals {
  region = "ap-southeast-2"
  tags = {
    Project     = "Home Command"
    Environment = "production"
  }
}

provider "aws" {
  region = local.region
  default_tags {
    tags = local.tags
  }
}

data "aws_caller_identity" "current" {}

locals {
  # arn:aws:iot:<region>:<account>, for the policies' resources.
  iot_arn = "arn:aws:iot:${local.region}:${data.aws_caller_identity.current.account_id}"
  # The hub's MQTT client id and thing name (hub/src/relay/certs.rs).
  hub_thing = "${var.hub_id}-hub"
  # Every topic of this hub's tunnels (hub/src/relay/mqtt.rs).
  topics = "hc/${var.hub_id}/t"
  # What the policy templates (policies/*.json.tftpl) are filled in with.
  policy_vars = {
    iot_arn   = local.iot_arn
    hub_thing = local.hub_thing
    topics    = local.topics
  }
}
