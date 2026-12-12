# IoT Core's own log, in CloudWatch: why a connection was refused, or why
# just-in-time provisioning didn't register a phone. It's set for the whole
# account in this region, not per hub.
#
# ERROR logs only failures, which costs next to nothing. For a closer look
# set iot_log_level = "INFO" or "DEBUG" in hub.auto.tfvars.json (DEBUG logs
# every message), apply, and set it back afterwards.

variable "iot_log_level" {
  description = "IoT Core's log level: ERROR, WARN, INFO, DEBUG or DISABLED."
  type        = string
  default     = "ERROR"
  validation {
    condition     = contains(["ERROR", "WARN", "INFO", "DEBUG", "DISABLED"], var.iot_log_level)
    error_message = "iot_log_level is ERROR, WARN, INFO, DEBUG or DISABLED."
  }
}

# The log group IoT Core writes to (its name is fixed), made here so its
# entries expire.
resource "aws_cloudwatch_log_group" "iot" {
  name              = "AWSIotLogsV2"
  retention_in_days = 14
}

resource "aws_iam_role" "iot_logging" {
  name = "home-command-iot-logging"
  assume_role_policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect    = "Allow"
      Principal = { Service = "iot.amazonaws.com" }
      Action    = "sts:AssumeRole"
    }]
  })
}

resource "aws_iam_role_policy_attachment" "iot_logging" {
  role       = aws_iam_role.iot_logging.name
  policy_arn = "arn:aws:iam::aws:policy/service-role/AWSIoTLogging"
}

resource "aws_iot_logging_options" "this" {
  default_log_level = var.iot_log_level
  role_arn          = aws_iam_role.iot_logging.arn

  depends_on = [
    aws_cloudwatch_log_group.iot,
    aws_iam_role_policy_attachment.iot_logging,
  ]
}
