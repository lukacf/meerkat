"""Compile logical service requirements for review without a Guide or a host.

An operation's declared effect is a constraint to verify against the selected
adapter. Only the destination can establish a binding or grant access.
"""
from __future__ import annotations

from typing import Annotated, Literal, TYPE_CHECKING

from pydantic import BaseModel, ConfigDict, Field, StringConstraints, model_validator

if TYPE_CHECKING:
    from .blueprint import Blueprint


# Match exact fixed roster identities. Do not fold whitespace or aliases in
# dictionary keys, which could otherwise overwrite another member's declaration.
MemberIdentity = Annotated[str, StringConstraints(
    strict=True, strip_whitespace=False, pattern=r"^[a-z][a-z0-9_-]{0,39}:(?:[a-z][a-z0-9_-]{0,19}|[1-9][0-9]*)$",
    max_length=61)]
LogicalName = Annotated[str, Field(pattern=r"^[a-z][a-z0-9_-]{0,79}$")]


class ServiceOperation(BaseModel):
    """One logical resource per operation. Frontend publication belongs to the host."""

    model_config = ConfigDict(extra="forbid", strict=True, frozen=True)
    role: Literal["service_connector"]
    operation: str = Field(pattern=r"^[a-z][a-z0-9_-]*(?:\.[a-z][a-z0-9_-]*)+$", max_length=192)
    effect: Literal["read", "write", "destructive", "device_actuation"]
    resource: LogicalName
    purpose: LogicalName


class ServiceRequest(ServiceOperation):
    review: Literal["operator"]


class MemberRequirements(BaseModel):
    model_config = ConfigDict(extra="forbid", strict=True)
    needs: list[ServiceOperation] = Field(default_factory=list, max_length=128,
        description="Resolve before this member starts.")
    may_request: list[ServiceRequest] = Field(default_factory=list, max_length=128,
        description="Requests this member can propose later for operator review.")

    @model_validator(mode="after")
    def distinct_scopes(self):
        scopes = set()
        for row in (*self.needs, *self.may_request):
            scope = (row.operation, row.resource)
            if scope in scopes:
                raise ValueError("Declare each operation and resource once per member across needs and may_request.")
            scopes.add(scope)
        if not scopes:
            raise ValueError("Declare at least one operation for this member.")
        return self


def validate_requirements(spec: Blueprint) -> None:
    """Check member restrictions without consulting a provider or inferring grants."""
    classes = {identity: item for item in spec.agent_classes for identity in item.identities()}
    effects = {}
    for identity, member in spec.requirements.items():
        if identity not in classes:
            raise ValueError("Capability requirements must name an existing member identity.")
        for row in (*member.needs, *member.may_request):
            if classes[identity].tools.read_only and row.effect != "read":
                raise ValueError("A read-only member can declare only read operations.")
            if effects.setdefault(row.operation, row.effect) != row.effect:
                raise ValueError("The same operation must have a consistent declared effect.")


class RequiredOperation(ServiceOperation):
    member: MemberIdentity


class RequestableOperation(ServiceRequest):
    member: MemberIdentity


class CompiledRequirements(BaseModel):
    """Portable, deterministic declaration. Contains no installation or runtime state."""

    model_config = ConfigDict(extra="forbid", frozen=True, strict=True)
    schema_version: Literal[1] = 1
    project: str = Field(pattern=r"^[a-z][a-z0-9-]{1,39}$")
    needs: tuple[RequiredOperation, ...]
    may_request: tuple[RequestableOperation, ...]


def compile_requirements(value: Blueprint | dict) -> CompiledRequirements:
    """Separate startup prerequisites from request intent, preserving the exact member."""
    from .blueprint import Blueprint

    # Recheck even in-memory edits to a previously validated, mutable blueprint.
    spec = Blueprint.model_validate(value.model_dump() if isinstance(value, Blueprint) else value)
    needs, requests = [], []
    for identity, member in sorted(spec.requirements.items()):
        for row in sorted(member.needs, key=lambda row: (row.operation, row.resource)):
            needs.append(RequiredOperation(member=identity, **row.model_dump()))
        for row in sorted(member.may_request, key=lambda row: (row.operation, row.resource)):
            requests.append(RequestableOperation(member=identity, **row.model_dump()))
    return CompiledRequirements(project=spec.project.slug, needs=tuple(needs), may_request=tuple(requests))
