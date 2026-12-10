pub mod core;
pub mod learning_tools;
pub mod registry;
pub mod research_tools;

pub use core::{
    FetchChunksByIdTool, RagSearchScopeTool, ReadArtifactTool, RecallAgentMemoriesTool,
    SaveAgentMemoryTool,
};
pub use learning_tools::{
    CreateGapFlashcardsTool, CreateMistakeRecordTool, GetKpGroundTruthChunksTool,
    GetKpMasteryAndPrereqsTool, LogScaffoldingSessionTool, QueueVariantDrillTool,
    RecordTeachbackEvidenceTool,
};
pub use registry::{AgentTool, ToolAccess, ToolContext, ToolOutput, ToolRegistry};
pub use research_tools::{
    FetchCitationNeighborsTool, LookupResultFactsTool, ReadPaperSummaryTool, RecordClaimAuditTool,
    RecordScreeningCandidateTool, RunManuscriptLintersTool, SearchAcademicProvidersTool,
    VerifyDoiMetadataTool, with_research_tools, with_research_tools_and_endpoints,
};

pub fn with_learning_tools() -> ToolRegistry {
    ToolRegistry::with_learning_tools()
}
