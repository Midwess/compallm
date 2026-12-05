import type { ModelCatalogCustomizeInput } from "$houdini/graphql/inputs";
const artifact = {
    "name": "IntegratedModelUpdate",
    "kind": "HoudiniMutation",
    "hash": "9f0d5ed7cca4170cf67e23d68c0ab0e7849ef5d0e53c5716a964bda8d7964361",
    "raw": `mutation IntegratedModelUpdate($id: ID!, $input: ModelCatalogCustomizeInput!, $providerId: ID!) {
    integratedModelUpdate(providerId: $providerId, id: $id, input: $input) {
        node {
            id
            catalog {
                name
                path
                contextTokens
                inputPrice
                outputPrice
                cachedPrice
                headerNames
                __typename
            }
            __typename
        }
        __typename
    }
}
`,

    "rootType": "Mutation",
    "stripVariables": [] as Array<string>,

    "selection": {
        "fields": {
            "integratedModelUpdate": {
                "type": "IntegratedModelPayload",
                "keyRaw": "integratedModelUpdate(providerId: $providerId, id: $id, input: $input)",

                "selection": {
                    "fields": {
                        "node": {
                            "type": "IntegratedModel",
                            "keyRaw": "node",

                            "selection": {
                                "fields": {
                                    "id": {
                                        "type": "ID",
                                        "keyRaw": "id",
                                        "visible": true,
                                    },

                                    "catalog": {
                                        "type": "IntegratedModelCatalog",
                                        "keyRaw": "catalog",

                                        "selection": {
                                            "fields": {
                                                "name": {
                                                    "type": "String",
                                                    "keyRaw": "name",
                                                    "visible": true,
                                                },

                                                "path": {
                                                    "type": "String",
                                                    "keyRaw": "path",
                                                    "nullable": true,
                                                    "visible": true,
                                                },

                                                "contextTokens": {
                                                    "type": "ContextTokens",
                                                    "keyRaw": "contextTokens",
                                                    "nullable": true,
                                                    "visible": true,
                                                },

                                                "inputPrice": {
                                                    "type": "String",
                                                    "keyRaw": "inputPrice",
                                                    "nullable": true,
                                                    "visible": true,
                                                },

                                                "outputPrice": {
                                                    "type": "String",
                                                    "keyRaw": "outputPrice",
                                                    "nullable": true,
                                                    "visible": true,
                                                },

                                                "cachedPrice": {
                                                    "type": "String",
                                                    "keyRaw": "cachedPrice",
                                                    "nullable": true,
                                                    "visible": true,
                                                },

                                                "headerNames": {
                                                    "type": "String",
                                                    "keyRaw": "headerNames",
                                                    "visible": true,
                                                },

                                                "__typename": {
                                                    "type": "String",
                                                    "keyRaw": "__typename",
                                                },
                                            },
                                        },

                                        "visible": true,
                                    },

                                    "__typename": {
                                        "type": "String",
                                        "keyRaw": "__typename",
                                    },
                                },
                            },

                            "visible": true,
                        },

                        "__typename": {
                            "type": "String",
                            "keyRaw": "__typename",
                        },
                    },
                },

                "visible": true,
            },
        },
    },

    "pluginData": {},

    "input": {
        "fields": {
            "providerId": "ID",
            "id": "ID",
            "input": "ModelCatalogCustomizeInput",
        },

        "types": {
            "ModelCatalogCustomizeInput": {
                "bodyDefaults": "ProviderBodyDefault",
                "cachedPrice": "ModelCatalogPriceInput",
                "capabilities": "ProviderModelCapability",
                "effortMapping": "ProviderEffortMapping",
                "headers": "ProviderHeader",
                "inputPrice": "ModelCatalogPriceInput",
                "limits": "ModelCatalogLimitsInput",
                "name": "String",
                "outputPrice": "ModelCatalogPriceInput",
                "path": "String",
                "protocol": "TextModelProtocol",
            },
            "ModelCatalogLimitsInput": {
                "context": "ContextTokens",
                "input": "ContextTokens",
                "output": "ContextTokens",
            },
            "ModelCatalogPriceInput": {
                "enabled": "Boolean",
                "value": "String",
            },
            "ProviderBodyDefault": {
                "key": "String",
                "value": "String",
            },
            "ProviderEffortMapping": {
                "high": "String",
                "low": "String",
                "max": "String",
                "medium": "String",
                "xhigh": "String",
            },
            "ProviderHeader": {
                "key": "String",
                "value": "String",
            },
        },

        "defaults": {},

        "runtimeScalars": {},
    },

} as const

export default artifact

export type IntegratedModelUpdate = {
	readonly "input": IntegratedModelUpdate$input;
	readonly "result": IntegratedModelUpdate$result;
};

export type IntegratedModelUpdate$result = {
	readonly integratedModelUpdate: {
		readonly node: {
			readonly id: string;
			readonly catalog: {
				readonly name: string;
				readonly path: string | null;
				readonly contextTokens: number | null;
				readonly inputPrice: string | null;
				readonly outputPrice: string | null;
				readonly cachedPrice: string | null;
				readonly headerNames: (string)[];
			};
		};
	};
};

export type IntegratedModelUpdate$input = {
	providerId: string;
	id: string;
	input: ModelCatalogCustomizeInput;
};

export type IntegratedModelUpdate$optimistic = {
	readonly integratedModelUpdate?: {
		readonly node?: {
			readonly id?: string;
			readonly catalog?: {
				readonly name?: string;
				readonly path?: string | null;
				readonly contextTokens?: number | null;
				readonly inputPrice?: string | null;
				readonly outputPrice?: string | null;
				readonly cachedPrice?: string | null;
				readonly headerNames?: (string)[];
			};
		};
	};
};

export type IntegratedModelUpdate$unmasked = {
	readonly integratedModelUpdate: {
		readonly node: {
			readonly id: string;
			readonly catalog: {
				readonly name: string;
				readonly path: string | null;
				readonly contextTokens: number | null;
				readonly inputPrice: string | null;
				readonly outputPrice: string | null;
				readonly cachedPrice: string | null;
				readonly headerNames: (string)[];
				readonly __typename: "IntegratedModelCatalog";
			};
			readonly __typename: "IntegratedModel";
		};
		readonly __typename: "IntegratedModelPayload";
	};
};

export type IntegratedModelUpdate$artifact = typeof artifact

"HoudiniHash=9f0d5ed7cca4170cf67e23d68c0ab0e7849ef5d0e53c5716a964bda8d7964361"
