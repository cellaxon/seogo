# Daily `seogo commit` with Windows Task Scheduler (user task, no admin).
# Usage: .\windows-task.ps1 -Workspace <folder> [-At 23:30] [-Name seogo-commit]
param([Parameter(Mandatory)][string]$Workspace, [string]$At = "23:30", [string]$Name = "seogo-commit")
$exe = (Get-Command seogo).Source
$action = New-ScheduledTaskAction -Execute $exe -Argument "--workspace `"$Workspace`" commit" -WorkingDirectory $Workspace
$trigger = New-ScheduledTaskTrigger -Daily -At $At
Register-ScheduledTask -TaskName $Name -Action $action -Trigger $trigger -Description "seogo daily commit (never pushes)" -Force
