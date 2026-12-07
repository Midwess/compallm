import artifact from '$houdini/artifacts/IntegratedModelSetEnabled.js'
import type { IntegratedModelSetEnabled$result, IntegratedModelSetEnabled$input, IntegratedModelSetEnabled$optimistic } from '$houdini/artifacts/IntegratedModelSetEnabled.js'
import { MutationStore } from '$houdini/plugins/houdini-svelte/runtime/stores/mutation.js'

export class IntegratedModelSetEnabledStore extends MutationStore<IntegratedModelSetEnabled$result, IntegratedModelSetEnabled$input, IntegratedModelSetEnabled$optimistic> {
    constructor() {
        super({
            artifact,
        })
    }
}
