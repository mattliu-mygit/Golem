/** The page's names for the types of what the plugin's actions print (api.gen.ts, which ts-rs
 * generates from crates/golem/src/page_types.rs). */
import type * as Api from './api.gen'

export type ExperimentList = Api.ExperimentListResponse
export type ExperimentCard = Api.ExperimentCardResponse
export type ExperimentStatus = ExperimentCard['status']
export type Experiment = Api.ExperimentResponse
export type ExperimentProgress = Api.ExperimentProgressResponse
export type ExperimentEvent = Api.ExperimentEventResponse
export type ExperimentSuggestion = Api.ExperimentSuggestionResponse
export type ExperimentPlan = Api.ExperimentPlanResponse
export type ExperimentResults = Api.ExperimentResultsResponse
export type ExperimentCallList = Api.ExperimentCallListResponse
export type ExperimentItemScores = Api.ExperimentItemScoresResponse
export type ExperimentComparison = Api.ExperimentComparisonResponse
export type ExperimentView = Api.ExperimentViewResponse
export type ArmDiff = Api.ExperimentArmDiffResponse
export type SafeguardException = Api.SafeguardExceptionResponse
export type ExperimentCostEstimate = Api.ExperimentCostEstimateResponse
export type ExperimentCostActual = Api.ExperimentCostActualResponse
export type ExperimentCostSpan = Api.ExperimentCostSpanResponse
